use super::*;

#[test]
fn cancellation_preserves_uncertain_submission_until_jenkins_proves_queue_removal() {
    let mut fixture = DeliveryFixture::new();
    let submission = fixture.port.config.spool_root.join(ACTION);
    std::fs::create_dir_all(&submission).unwrap();
    durable_json(
        &fixture.action_path("jenkins.json"),
        &json!({"post_started":true,"queue_id":7}),
        0o600,
    )
    .unwrap();
    let target = verify_request();
    let parameters = fixture.port.parameters(&target).unwrap();
    let job = fixture.port.config.jenkins_job.clone();
    fixture.observation(
        vec![json!({"id":7,"parameters":parameters,"job":job})],
        vec![],
    );
    fixture.jenkins("cancel", &["7"], Ok(b"cancelled=true\n".to_vec()));
    let pending = fixture.port.cancel(&cancel_request(), &lease_ok).unwrap();
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["receipt"]["queue_id"], 7);
    let marker: Value =
        serde_json::from_slice(&std::fs::read(submission.join("cancelled")).unwrap()).unwrap();
    assert_eq!(marker["cancel_action_id"], CANCEL);
    fixture.assert_finished();

    for (ack, status) in [("false", "pending"), ("true", "cancelled")] {
        fixture.observation(vec![], vec![]);
        fixture.jenkins(
            "queue",
            &["7"],
            Ok(format!("queue_id=7\ncancelled={ack}\nbuild_number=not_reported\n").into_bytes()),
        );
        let receipt = fixture.port.cancel(&cancel_request(), &lease_ok).unwrap();
        assert_eq!(receipt["status"], status);
        if status == "cancelled" {
            assert_eq!(receipt["receipt"]["process_started"], false);
            assert_eq!(receipt["receipt"]["target_action_id"], ACTION);
        }
        fixture.assert_finished();
    }
}

#[test]
fn cancellation_does_not_infer_cleanup_from_a_finished_jenkins_build() {
    let mut fixture = DeliveryFixture::new();
    let parameter = fixture.port.parameters(&verify_request()).unwrap();
    let job = fixture.port.config.jenkins_job.clone();
    fixture.observation(
        vec![],
        vec![json!({"number":13,"queue_id":7,"building":true,"parameters":parameter})],
    );
    fixture.jenkins(
        "stop-build",
        &[&job, "13"],
        Ok(b"stop_requested=true\n".to_vec()),
    );
    let stopping = fixture.port.cancel(&cancel_request(), &lease_ok).unwrap();
    assert_eq!(stopping["status"], "pending");
    assert_eq!(stopping["receipt"]["build_number"], 13);

    fixture.observation(
        vec![],
        vec![json!({"number":13,"queue_id":7,"building":false,"parameters":parameter})],
    );
    let stopped = fixture.port.cancel(&cancel_request(), &lease_ok).unwrap();
    assert_eq!(stopped["status"], "pending");
    assert!(stopped["receipt"]["cleanup_confirmed"].is_null());
    assert_eq!(
        stopped["summary"],
        "Jenkins stopped; waiting for the trusted process cleanup receipt."
    );
    fixture.assert_finished();
}
