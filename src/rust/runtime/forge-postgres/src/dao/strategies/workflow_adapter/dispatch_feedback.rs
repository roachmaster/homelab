//! Owner review and feedback methods forwarded to their transaction statements.

macro_rules! forward_owner_feedback {
    () => {
        fn other_actions_busy(&mut self, workflow_id: Uuid, action_id: Uuid) -> R<bool> {
            self.tx_feedback_followup_other_actions_busy(workflow_id, action_id)
        }

        fn feedback_packet(
            &mut self,
            feedback_id: Uuid,
            project: &str,
            task_id: Uuid,
        ) -> R<OptVal> {
            self.tx_feedback_followup_feedback_packet(feedback_id, project, task_id)
        }

        fn feedback_review(&mut self, project: &str, task_id: Uuid, review_id: Uuid) -> R<OptVal> {
            self.tx_feedback_followup_feedback_review(project, task_id, review_id)
        }

        fn recovery_busy(&mut self, workflow_id: Uuid, task_id: Uuid) -> R<bool> {
            self.tx_feedback_followup_recovery_busy(workflow_id, task_id)
        }

        fn recovery_budget(&mut self, workflow_id: Uuid) -> R<Value> {
            self.tx_feedback_followup_recovery_budget(workflow_id)
        }

        fn recovery_attempt_ready(&mut self, finished_at: &str) -> R<bool> {
            self.tx_feedback_followup_recovery_attempt_ready(finished_at)
        }

        fn feedback_resume_used(&mut self, workflow_id: Uuid, feedback_id: &str) -> R<i64> {
            self.tx_feedback_followup_feedback_resume_used(workflow_id, feedback_id)
        }

        fn needs_reconcile_witness(
            &mut self,
            project: &str,
            task_id: Uuid,
            attempt_id: &str,
            finished_at: &str,
        ) -> R<Option<Uuid>> {
            self.tx_feedback_followup_needs_reconcile_witness(
                project,
                task_id,
                attempt_id,
                finished_at,
            )
        }

        fn previous_attempt_id(
            &mut self,
            project: &str,
            task_id: Uuid,
            attempt_no: i64,
        ) -> R<Option<Uuid>> {
            self.tx_feedback_followup_previous_attempt_id(project, task_id, attempt_no)
        }

        fn author_feedback_proof(&mut self, attempt_id: Uuid, kind: &str) -> R<OptVal> {
            self.tx_feedback_followup_author_feedback_proof(attempt_id, kind)
        }

        fn owner_source_history(
            &mut self,
            workflow_id: Uuid,
            source_key: &str,
            source_pattern: &str,
            policies: &[String],
            limit: i64,
        ) -> R<Vec<Value>> {
            self.tx_feedback_followup_owner_source_history(
                workflow_id,
                source_key,
                source_pattern,
                policies,
                limit,
            )
        }

        fn owner_followup_actions(
            &mut self,
            project: &str,
            workflow_id: Uuid,
            source_pattern: &str,
            policy: &str,
            task_id: &str,
            idempotency_key: &str,
        ) -> R<Vec<Value>> {
            self.tx_feedback_followup_owner_followup_actions(
                project,
                workflow_id,
                source_pattern,
                policy,
                task_id,
                idempotency_key,
            )
        }

        fn owner_followup_orphaned(
            &mut self,
            workflow_id: Uuid,
            source_pattern: &str,
            policy: &str,
        ) -> R<bool> {
            self.tx_feedback_followup_owner_followup_orphaned(workflow_id, source_pattern, policy)
        }

        fn owner_workflow_busy(&mut self, workflow_id: Uuid) -> R<bool> {
            self.tx_feedback_followup_owner_workflow_busy(workflow_id)
        }

        fn deadline_retry_count(&mut self, workflow_id: Uuid) -> R<i64> {
            self.tx_feedback_followup_deadline_retry_count(workflow_id)
        }

        fn verification_retries_sum(&mut self, workflow_id: Uuid, review_id: Uuid) -> R<i64> {
            self.tx_feedback_followup_verification_retries_sum(workflow_id, review_id)
        }

        fn receipt_review_actions(
            &mut self,
            project: &str,
            workflow_id: Uuid,
            review_id: &str,
            policies: &[String],
        ) -> R<Vec<Value>> {
            self.tx_feedback_followup_receipt_review_actions(
                project,
                workflow_id,
                review_id,
                policies,
            )
        }

        fn latest_review(&mut self, project: &str, task_id: Uuid) -> R<OptVal> {
            self.tx_feedback_followup_latest_review(project, task_id)
        }

        fn peer_for_source_review(
            &mut self,
            workflow_id: Uuid,
            source_task_id: Uuid,
            source_review_id: Uuid,
        ) -> R<OptVal> {
            self.tx_feedback_followup_peer_for_source_review(
                workflow_id,
                source_task_id,
                source_review_id,
            )
        }

        fn decided_action_for_review(
            &mut self,
            workflow_id: Uuid,
            workflow_review_id: Uuid,
        ) -> R<OptVal> {
            self.tx_feedback_followup_decided_action_for_review(workflow_id, workflow_review_id)
        }

        fn critic_attempt_binding(
            &mut self,
            project: &str,
            task_id: Uuid,
            attempt_id: Uuid,
        ) -> R<OptVal> {
            self.tx_feedback_followup_critic_attempt_binding(project, task_id, attempt_id)
        }

        fn owner_capability(&mut self) -> R<OptVal> {
            self.tx_feedback_followup_owner_capability()
        }

        fn insert_control_receipt(
            &mut self,
            project: &str,
            task_id: Uuid,
            action: &str,
            idempotency_key: &str,
            intent_digest: &str,
            base_revision: i64,
            result_revision: i64,
            receipt: &Value,
        ) -> R<()> {
            self.tx_feedback_followup_insert_control_receipt(
                super::tx_feedback_followup::ControlReceiptParams {
                    project,
                    task_id,
                    action,
                    idempotency_key,
                    intent_digest,
                    base_revision,
                    result_revision,
                    receipt,
                },
            )
        }

        fn owner_queue_task(
            &mut self,
            project: &str,
            task_id: Uuid,
            workspace_digest: &str,
            feedback_id: Uuid,
            feedback_sha256: &str,
            note: &str,
        ) -> Result<Option<i64>, WorkError> {
            self.tx_feedback_followup_owner_queue_task(
                project,
                task_id,
                workspace_digest,
                feedback_id,
                feedback_sha256,
                note,
            )
        }

        fn make_feedback(
            &mut self,
            review_id: Uuid,
            task_id: Uuid,
            summary: &str,
            findings: &Value,
        ) -> R<Option<Uuid>> {
            self.tx_feedback_followup_make_feedback(review_id, task_id, summary, findings)
        }

        fn feedback_by_id(&mut self, feedback_id: Uuid) -> R<OptVal> {
            self.tx_feedback_followup_feedback_by_id(feedback_id)
        }

        fn clear_pending_review(
            &mut self,
            review_id: Uuid,
            previous_review_id: Uuid,
        ) -> Result<u64, WorkError> {
            self.tx_feedback_followup_clear_pending_review(review_id, previous_review_id)
        }
    };
}

pub(super) use forward_owner_feedback;
