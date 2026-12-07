use crate::service::Rejection;
use crate::session::workspace::{WorkspaceReply, WorkspaceRequest, Workspaces};
use forge_ide_ui::protocol::WorkspaceSnapshot;
#[test]
fn inert_memory_save_preserves_chat_and_rotated_lease_rejects_stale_writers() {
    let mut store = Workspaces::default();
    let tab = "b".repeat(32);
    let WorkspaceReply::Restored { lease, .. } = store
        .handle(WorkspaceRequest::Restore {
            tab: tab.clone(),
            history: false,
            models: false,
            preserve_chat: true,
        })
        .unwrap()
    else {
        panic!("restore")
    };
    let snapshot:Box<WorkspaceSnapshot>=Box::new(serde_json::from_value(serde_json::json!({"chat":{"selected":0,"conversations":[{"messages":[],"draft":"retained"}]},"workbench":null,"workbench_open":false})).unwrap());
    store
        .handle(WorkspaceRequest::Save {
            tab: tab.clone(),
            lease: lease.clone(),
            revision: 1,
            snapshot: snapshot.clone(),
            preserve_chat: true,
        })
        .unwrap();
    let WorkspaceReply::Restored {
        lease: next_lease,
        snapshot: restored,
    } = store
        .handle(WorkspaceRequest::Restore {
            tab: tab.clone(),
            history: false,
            models: false,
            preserve_chat: true,
        })
        .unwrap()
    else {
        panic!("restore")
    };
    assert_eq!(restored.as_ref().unwrap().chat, snapshot.chat);
    assert!(matches!(
        store.handle(WorkspaceRequest::Save {
            tab: tab.clone(),
            lease,
            revision: 2,
            snapshot: snapshot.clone(),
            preserve_chat: true
        }),
        Err(Rejection::Denied)
    ));
    let mut changed = snapshot.clone();
    changed.chat.conversations[0].draft = "overwrite".into();
    assert!(matches!(
        store.handle(WorkspaceRequest::Save {
            tab: tab.clone(),
            lease: next_lease.clone(),
            revision: 1,
            snapshot: changed,
            preserve_chat: true
        }),
        Err(Rejection::Invalid)
    ));
    let mut workspace = snapshot;
    workspace.workbench_open = true;
    store
        .handle(WorkspaceRequest::Save {
            tab: tab.clone(),
            lease: next_lease,
            revision: 1,
            snapshot: workspace,
            preserve_chat: true,
        })
        .unwrap();
    assert_eq!(
        store.0[&tab].snapshot.as_ref().unwrap().chat.conversations[0].draft,
        "retained"
    );
    assert!(store.0[&tab].snapshot.as_ref().unwrap().workbench_open);
}

#[test]
fn inert_restore_is_explicit_and_excludes_optional_hydration() {
    let tab = "a".repeat(32);
    let request: WorkspaceRequest = serde_json::from_value(
        serde_json::json!({"operation":"restore","tab":tab,"preserve_chat":true}),
    )
    .unwrap();
    assert!(request.is_valid());
    for value in [
        serde_json::json!({"operation":"restore","tab":tab}),
        serde_json::json!({"operation":"restore","tab":tab,"preserve_chat":false}),
        serde_json::json!({"operation":"restore","tab":tab,"history":true,"models":true}),
    ] {
        assert!(!serde_json::from_value::<WorkspaceRequest>(value)
            .unwrap()
            .is_valid());
    }
    for hydration in ["history", "models"] {
        let mut value = serde_json::to_value(&request).unwrap();
        value[hydration] = true.into();
        assert!(!serde_json::from_value::<WorkspaceRequest>(value)
            .unwrap()
            .is_valid());
    }
    assert!(serde_json::from_value::<WorkspaceRequest>(
        serde_json::json!({"operation":"restore","tab":tab,"preserve_chat":1})
    )
    .is_err());
}
