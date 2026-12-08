//! Catalog-backed dispatch for Studio game routes.

use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};

use crate::artifact;
use crate::boot::{StudioStoreRequest, StudioStoreResponse};
use crate::store::{BuildRow, Store, StoreError};
use super::admission::{
    build_id_ok, checked_keys, intent_ok, invalid, is_int, not_found, revision_ok, Rejected,
    ServiceResult,
};
use super::catalog::{Catalog, PROFILE};

const ROUTES: [(&str, &str, &str); 6] = [
    (
        "game.project.list",
        "game_project_list",
        "game_projects_listed",
    ),
    (
        "game.project.get",
        "game_project_get",
        "game_project_opened",
    ),
    (
        "game.build.submit",
        "game_build_submit",
        "game_build_submitted",
    ),
    ("game.build.get", "game_build_get", "game_build_status"),
    (
        "game.build.cancel",
        "game_build_cancel",
        "game_build_cancelled",
    ),
    (
        "game.artifact.get",
        "game_artifact_get",
        "game_artifact_opened",
    ),
];

pub struct Service<S = Store> {
    pub store: S,
    pub catalog: Catalog,
    pub preview_origin: String,
    pub signing_key: Vec<u8>,
}

impl<S> Service<S>
where
    S: IoClient<Request = StudioStoreRequest, Response = StudioStoreResponse, Error = StoreError>,
{
    fn load_build(&self, request: StudioStoreRequest) -> ServiceResult<BuildRow> {
        match self.store.execute(request)? {
            StudioStoreResponse::Build(build) => build.ok_or_else(not_found),
            StudioStoreResponse::LeaseUpdated(_) => Err(Rejected::new(503, "unavailable")),
        }
    }

    fn artifact_view(&self, row: &BuildRow) -> Value {
        match &row.artifact_digest {
            None => Value::Null,
            Some(digest) => {
                let token = artifact::sign(&self.signing_key, digest, None);
                json!({
                    "sha256": digest,
                    "bytes": row.artifact_bytes,
                    "preview_url": format!(
                        "{}/preview/{}/{}/index.html",
                        self.preview_origin, digest, token
                    ),
                })
            }
        }
    }

    pub(super) fn build_view(&self, row: &BuildRow) -> Value {
        json!({
            "build_id": row.build_id,
            "project": {"node": row.node_alias, "project": row.project_alias},
            "revision": row.revision,
            "profile": row.profile,
            "state": row.state,
            "events": row
                .events
                .iter()
                .map(|event| json!({"sequence": event.sequence, "state": event.state}))
                .collect::<Vec<_>>(),
            "artifact": self.artifact_view(row),
        })
    }

    pub fn dispatch(
        &self,
        destination: &str,
        request_id: &str,
        body: &Value,
    ) -> Result<(u16, Value), Rejected> {
        let Some((_, request_kind, reply_kind)) =
            ROUTES.iter().find(|(name, _, _)| *name == destination)
        else {
            return Err(not_found());
        };
        let object = body.as_object().ok_or_else(invalid)?;
        if object.get("kind").and_then(Value::as_str) != Some(request_kind)
            || object.get("request_id").and_then(Value::as_str) != Some(request_id)
        {
            return Err(invalid());
        }
        let mut fields = Map::new();
        let mut status = 200u16;
        if destination == "game.project.list" {
            checked_keys(body, &["kind", "request_id"], &[])?;
            fields.insert(
                "projects".to_string(),
                Value::Array(
                    self.catalog
                        .projects
                        .values()
                        .map(|project| project.view())
                        .collect(),
                ),
            );
        } else {
            let (key, project) = self.catalog.get(object.get("project"))?;
            let common = ["kind", "request_id", "project"];
            if destination == "game.project.get" {
                checked_keys(body, &common, &[])?;
                fields.insert("project".to_string(), project.view());
            } else if destination == "game.build.submit" {
                let mut required = common.to_vec();
                required.extend(["revision", "profile", "idempotency_key"]);
                checked_keys(body, &required, &[])?;
                let revision = object.get("revision").and_then(Value::as_str).unwrap_or("");
                let profile = object.get("profile").and_then(Value::as_str).unwrap_or("");
                let intent = object
                    .get("idempotency_key")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !revision_ok(revision) || profile != PROFILE || !intent_ok(intent) {
                    return Err(invalid());
                }
                let record = self.load_build(StudioStoreRequest::Submit {
                    project: key,
                    revision: revision.into(),
                    profile: profile.into(),
                    intent: intent.into(),
                    max_builds: self.catalog.max_builds,
                    approved_revision: project.revision.clone(),
                    source_recipe: project.source_recipe(),
                })?;
                fields.insert("build".to_string(), self.build_view(&record));
                status = 202;
            } else {
                let optional: &[&str] = if destination == "game.build.get" {
                    &["after_sequence"]
                } else {
                    &[]
                };
                let mut required = common.to_vec();
                required.push("build_id");
                checked_keys(body, &required, optional)?;
                let build_id = object.get("build_id").and_then(Value::as_str).unwrap_or("");
                let cursor = object.get("after_sequence").cloned().unwrap_or(json!(0));
                if !build_id_ok(build_id)
                    || !is_int(&cursor)
                    || !(0..=i64::from(i32::MAX)).contains(&cursor.as_i64().unwrap_or(-1))
                {
                    return Err(invalid());
                }
                if destination == "game.build.cancel" {
                    let record = self.load_build(StudioStoreRequest::Cancel {
                        project: key,
                        build_id: build_id.into(),
                    })?;
                    fields.insert("build".to_string(), self.build_view(&record));
                } else {
                    let record = self.load_build(StudioStoreRequest::Status {
                        node_alias: key.0,
                        project_alias: key.1,
                        build_id: build_id.into(),
                        after_sequence: cursor.as_i64().unwrap_or(0) as i32,
                    })?;
                    if destination == "game.artifact.get" {
                        let preview = self.artifact_view(&record);
                        if preview.is_null() {
                            return Err(not_found());
                        }
                        fields.insert("artifact".to_string(), preview);
                    } else {
                        fields.insert("build".to_string(), self.build_view(&record));
                    }
                }
            }
        }
        let mut reply = Map::new();
        reply.insert("kind".to_string(), json!(reply_kind));
        reply.insert("request_id".to_string(), json!(request_id));
        for (key, value) in fields {
            reply.insert(key, value);
        }
        Ok((status, Value::Object(reply)))
    }
}
