use super::*;

struct FakeAdapter;

impl ModelAdapterPort for FakeAdapter {
    fn ready_model(&self) -> Result<Option<String>, ModelError> {
        Ok(Some("gpt-oss-20b".to_string()))
    }

    fn load_model(&self, _model: &str) -> Result<(), ModelError> {
        Ok(())
    }

    fn generate(
        &self,
        _model: &str,
        _request: &Value,
        _allow_partial: bool,
        _stop: &StopFlag,
    ) -> Result<(String, Value, String), ModelError> {
        Ok((
            "hello".to_string(),
            json!({
                "prompt_tokens": 10,
                "completion_tokens": 5,
                "total_tokens": 15,
                "cached_tokens": 3,
                "negative": -1,
                "fractional": 1.5,
            }),
            "stop".to_string(),
        ))
    }

    fn interrupt(&self) {}
}

fn job(model: &str) -> GpuJob {
    GpuJob {
        run_id: "11111111-1111-1111-1111-111111111111".to_string(),
        attempt_token: "22222222-2222-2222-2222-222222222222".to_string(),
        model: model.to_string(),
        messages: json!([]),
        max_tokens: json!(128),
        temperature: json!(0.7),
        allow_partial: false,
        mail_profile: None,
    }
}

#[test]
fn outcome_filters_usage_to_bounded_ints() {
    let outcome = generate_outcome(&FakeAdapter, &job("gpt-oss-20b"), &StopFlag::new());
    assert_eq!(outcome["answer"], json!("hello"));
    assert_eq!(outcome["finish_reason"], json!("stop"));
    assert_eq!(
        outcome["usage"],
        json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15})
    );
}

#[test]
fn mail_profile_binding_is_enforced_both_ways() {
    let outcome = generate_outcome(&FakeAdapter, &job(MAIL_MODEL), &StopFlag::new());
    assert_eq!(outcome, json!({"error": "mail_profile_mismatch"}));
    let mut with_profile = job("gpt-oss-20b");
    with_profile.mail_profile = Some(json!({"id": "x"}));
    let outcome = generate_outcome(&FakeAdapter, &with_profile, &StopFlag::new());
    assert_eq!(outcome, json!({"error": "mail_profile_mismatch"}));
    let mut mail = job(MAIL_MODEL);
    mail.mail_profile = Some(json!({"id": "x"}));
    let outcome = generate_outcome(&FakeAdapter, &mail, &StopFlag::new());
    assert_eq!(outcome["answer"], json!("hello"));
}

#[test]
fn operational_classifies_connection_sqlstates() {
    let connection = WorkerError::store(500, "sql_error", "[08006] connection failure");
    assert!(operational(&connection));
    let constraint = WorkerError::store(500, "sql_error", "[23505] duplicate key");
    assert!(!operational(&constraint));
}
