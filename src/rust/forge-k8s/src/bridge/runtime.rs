//! Register host-privileged runtime verification and immutable staging.

use super::{
    BridgeBuildError, K8sBridgeContext, K8sKind, K8sPayload, K8sResponse, CONTRACT_VERSION,
    ROUTE_RUNTIME_RELEASE_PROMOTE, ROUTE_RUNTIME_RELEASE_STAGE, ROUTE_RUNTIME_RELEASE_VERIFY_CI,
};
use crate::error::K8sError;
use crate::port::{HelmRequest, HelmResponse, K3sRequest, K3sResponse};
use crate::runtime_release::{ci_smoke, promotion, stage};
use forge_core::bridge::RegistryBuilder;
use forge_core::ingress::RouteKey;
use forge_core::io_client::IoClient;

pub(super) fn register<'a, K, H, P>(
    builder: &mut RegistryBuilder<'a, K8sPayload, K8sBridgeContext<K, H, P>, K8sResponse, K8sError>,
) -> Result<(), BridgeBuildError>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError> + 'a,
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError> + Clone + 'a,
    P: 'a,
{
    builder.register(
        RouteKey::new(ROUTE_RUNTIME_RELEASE_STAGE, CONTRACT_VERSION)?,
        K8sKind::RuntimeReleaseStage,
        |payload, ctx| {
            let K8sPayload::RuntimeReleaseStage(input) = payload else {
                unreachable!("bridge guarantees variant match");
            };
            stage(ctx.state.fs.as_ref(), &ctx.state.k3s, input).map(K8sResponse::RuntimeRelease)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_RUNTIME_RELEASE_VERIFY_CI, CONTRACT_VERSION)?,
        K8sKind::RuntimeReleaseVerifyCi,
        |payload, ctx| {
            let K8sPayload::RuntimeReleaseVerifyCi(input) = payload else {
                unreachable!("bridge guarantees variant match");
            };
            ci_smoke::run(
                ctx.state.fs.as_ref(),
                &ctx.state.k3s,
                ctx.state.helm.clone(),
                &ctx.state.config,
                input,
            )
            .map(K8sResponse::RuntimeCiSmoke)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_RUNTIME_RELEASE_PROMOTE, CONTRACT_VERSION)?,
        K8sKind::RuntimeReleasePromote,
        |payload, ctx| {
            let K8sPayload::RuntimeReleasePromote(input) = payload else {
                unreachable!("bridge guarantees variant match");
            };
            promotion::promote(
                ctx.state.fs.as_ref(),
                &ctx.state.k3s,
                ctx.state.helm.clone(),
                &ctx.state.config,
                input,
            )
            .map(K8sResponse::RuntimeReleasePromotion)
        },
    )?;
    Ok(())
}
