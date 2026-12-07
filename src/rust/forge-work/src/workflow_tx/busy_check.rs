/// Which quiescence probe a caller needs: the EXISTS composites
/// differ per ingress (publications/reviews at different status
/// sets), so each is named, mirroring the named-query discipline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyCheck {
    /// _verify_peer_recovery_source: workflow tasks in any stop
    /// state, live attempts, pending/leased actions,
    /// publications in any state, reviews pending/checking.
    PeerSource,
    /// The native-timeout / preparation / source-readiness
    /// gate: tasks queued/running/cancel_requested, actions
    /// pending/leased, publications pending/checking/publishing,
    /// reviews pending/checking.
    Ingress,
    /// ProviderModelRouteRecovery: live attempts, actions
    /// pending/leased, workflow reviews pending/reviewing,
    /// reviews pending/checking, publications
    /// pending/checking/publishing.
    ModelRoute,
    /// retry_preparation / defer_source_readiness: the
    /// PeerSource composite with publications narrowed to
    /// pending/checking/publishing.
    Preparation,
    /// _wait_or_resume's quiescence gate: tasks
    /// queued/running/cancelled/cancel_requested or with
    /// cancelled_at set, actions pending/leased, live
    /// attempts.
    QuotaWait,
    /// The native-CI recoveries' quiescence gate (postfix +
    /// reprepare, verbatim in both Python modules): the
    /// broad task set, attempts not stopped or still
    /// reserved/leased, actions pending/leased, reviews
    /// pending/checking, publications
    /// pending/checking/publishing.
    NativeCiRecovery,
}
