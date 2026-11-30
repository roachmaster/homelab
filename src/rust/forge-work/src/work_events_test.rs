use super::*;

#[test]
fn test_as_str() {
    assert_eq!(EventKind::Queued.as_str(), "queued");
    assert_eq!(EventKind::Started.as_str(), "started");
    assert_eq!(EventKind::Checkpoint.as_str(), "checkpoint");
    assert_eq!(EventKind::AwaitingReview.as_str(), "awaiting_review");
    assert_eq!(EventKind::Resumed.as_str(), "resumed");
    assert_eq!(EventKind::Cancelled.as_str(), "cancelled");
    assert_eq!(EventKind::CancelRequested.as_str(), "cancel_requested");
    assert_eq!(EventKind::Completed.as_str(), "completed");
    assert_eq!(EventKind::Failed.as_str(), "failed");
    assert_eq!(EventKind::NeedsReconcile.as_str(), "needs_reconcile");
    assert_eq!(EventKind::QuotaBlocked.as_str(), "quota_blocked");
    assert_eq!(EventKind::BlockedPermission.as_str(), "blocked_permission");
}

#[test]
fn test_parse() {
    assert_eq!(EventKind::parse("queued"), Some(EventKind::Queued));
    assert_eq!(EventKind::parse("started"), Some(EventKind::Started));
    assert_eq!(EventKind::parse("checkpoint"), Some(EventKind::Checkpoint));
    assert_eq!(
        EventKind::parse("awaiting_review"),
        Some(EventKind::AwaitingReview)
    );
    assert_eq!(EventKind::parse("resumed"), Some(EventKind::Resumed));
    assert_eq!(EventKind::parse("cancelled"), Some(EventKind::Cancelled));
    assert_eq!(
        EventKind::parse("cancel_requested"),
        Some(EventKind::CancelRequested)
    );
    assert_eq!(EventKind::parse("completed"), Some(EventKind::Completed));
    assert_eq!(EventKind::parse("failed"), Some(EventKind::Failed));
    assert_eq!(
        EventKind::parse("needs_reconcile"),
        Some(EventKind::NeedsReconcile)
    );
    assert_eq!(
        EventKind::parse("quota_blocked"),
        Some(EventKind::QuotaBlocked)
    );
    assert_eq!(
        EventKind::parse("blocked_permission"),
        Some(EventKind::BlockedPermission)
    );
    assert_eq!(EventKind::parse("bogus"), None);
}

#[test]
fn test_requires_cause() {
    assert!(EventKind::NeedsReconcile.requires_cause());
    assert!(EventKind::Cancelled.requires_cause());
    assert!(EventKind::CancelRequested.requires_cause());
    assert!(EventKind::Failed.requires_cause());
    assert!(!EventKind::Queued.requires_cause());
    assert!(!EventKind::Started.requires_cause());
    assert!(!EventKind::Checkpoint.requires_cause());
    assert!(!EventKind::AwaitingReview.requires_cause());
    assert!(!EventKind::Resumed.requires_cause());
    assert!(!EventKind::QuotaBlocked.requires_cause());
    assert!(!EventKind::BlockedPermission.requires_cause());
}
