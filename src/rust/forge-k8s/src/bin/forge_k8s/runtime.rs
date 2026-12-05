//! Parse role staging and protected CI planner verification commands.

use super::flag_value;
use forge_k8s::bridge::{
    K8sPayload, ROUTE_RUNTIME_RELEASE_PROMOTE, ROUTE_RUNTIME_RELEASE_STAGE,
    ROUTE_RUNTIME_RELEASE_VERIFY_CI,
};
use forge_k8s::runtime_release::ci_smoke::VerifyInput;
use forge_k8s::runtime_release::{Input, RuntimeRole};

pub(super) fn parse(cmd: &str, args: &[String]) -> Result<(&'static str, K8sPayload), String> {
    flag_value(args, "--config").ok_or("missing --config")?;
    let smoke = cmd == "runtime-release-verify-ci";
    let role = if smoke {
        RuntimeRole::Ci
    } else {
        flag_value(args, "--role")
            .unwrap_or("pg-proxy")
            .parse::<RuntimeRole>()
            .map_err(|error| error.to_string())?
    };
    let input = Input {
        role,
        artifact: flag_value(args, "--artifact")
            .ok_or("missing --artifact")?
            .into(),
        commit: flag_value(args, "--commit")
            .ok_or("missing --commit")?
            .into(),
        sha256: flag_value(args, "--sha256")
            .ok_or("missing --sha256")?
            .into(),
    };
    if cmd == "runtime-release-promote" {
        return Ok((
            ROUTE_RUNTIME_RELEASE_PROMOTE,
            K8sPayload::RuntimeReleasePromote(forge_k8s::runtime_release::promotion::Promotion {
                artifact: input,
                main_action: flag_value(args, "--main-action")
                    .ok_or("missing --main-action")?
                    .into(),
                claim_uid: flag_value(args, "--claim-uid")
                    .ok_or("missing --claim-uid")?
                    .into(),
                values: flag_value(args, "--values")
                    .ok_or("missing --values")?
                    .into(),
            }),
        ));
    }
    if smoke {
        let action_id = flag_value(args, "--main-action").ok_or("missing --main-action")?;
        return Ok((
            ROUTE_RUNTIME_RELEASE_VERIFY_CI,
            K8sPayload::RuntimeReleaseVerifyCi(VerifyInput {
                artifact: input,
                action_id: action_id.into(),
            }),
        ));
    }
    let main_action = flag_value(args, "--main-action").map(str::to_owned);
    if role == RuntimeRole::Ci && main_action.is_none() {
        return Err("CI staging requires --main-action".into());
    }
    Ok((
        ROUTE_RUNTIME_RELEASE_STAGE,
        K8sPayload::RuntimeReleaseStage(forge_k8s::runtime_release::StageInput {
            artifact: input,
            main_action,
        }),
    ))
}
