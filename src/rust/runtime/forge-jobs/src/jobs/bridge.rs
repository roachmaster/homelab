//! Typed-command bridge binding for `forge-jobs`.

use super::{Command, JobError, JobStore, Kind, Owner, Reply};
use forge_core::bridge::{Bridge, RegistryBuilder};
use forge_core::ingress::{AdmissionPolicy, RouteKey};
use std::sync::Arc;

/// Bind typed commands through the normal Forge bridge. Admission and the owner
/// come from the host and cannot be selected by a command payload.
pub fn bridge<S: JobStore, A: AdmissionPolicy<Owner>>(
    store: Arc<S>,
    admission: A,
) -> Bridge<'static, Command, Owner, Reply, JobError, A> {
    bind(store, admission, |owner| Ok(owner.clone()))
}

pub fn authenticated_bridge<S: JobStore>(
    store: Arc<S>,
    admission: forge_core::access::RoutePolicy,
) -> Bridge<
    'static,
    Command,
    forge_core::access::Context,
    Reply,
    JobError,
    forge_core::access::RoutePolicy,
> {
    bind(store, admission, |context| Owner::new(context.subject()))
}

fn bind<S: JobStore, C: 'static, A: AdmissionPolicy<C>>(
    store: Arc<S>,
    admission: A,
    resolve: fn(&C) -> Result<Owner, JobError>,
) -> Bridge<'static, Command, C, Reply, JobError, A> {
    let mut routes = RegistryBuilder::new();
    for (destination, kind) in [
        ("jobs.submit", Kind::Submit),
        ("jobs.status", Kind::Status),
        ("jobs.cancel", Kind::Cancel),
    ] {
        let store = Arc::clone(&store);
        routes
            .register(
                RouteKey::new(destination, 1).expect("fixed job route"),
                kind,
                move |command, context| {
                    let owner = resolve(context)?;
                    match command {
                        Command::Submit { key, work } => {
                            store.submit(&owner, &key, work).map(Reply::Submitted)
                        }
                        Command::Status { id } => store.status(&owner, id).map(Reply::Status),
                        Command::Cancel { id } => store.cancel(&owner, id).map(Reply::Cancelled),
                    }
                },
            )
            .expect("unique job route");
    }
    Bridge::new(routes.freeze(), admission)
}
