use super::super::phases::test_evidence::failed_cases;
use serde_json::json;

#[test]
fn records_only_counted_names_from_the_specific_cargo_target() {
    let prefix="test another::test ... FAILED\nfailures:\n    tests::lost_receipt\n\ntest result: FAILED. 5 passed; 1 failed; 0 ignored;\n\n";
    let data =
        format!("{prefix}error: test failed, to rerun pass `-p forge-work --test dispatch`\n");
    assert_eq!(
        failed_cases(data.as_bytes()),
        Some(
            json!({"target":{"package":"forge-work","kind":"test","name":"dispatch"},
            "cases":["tests::lost_receipt"],"failed":1,"omitted":0})
        )
    );
    for bad in [
        data.replace("1 failed", "2 failed"),
        data.replace("tests::lost_receipt", "a/path or secret"),
        data.replace("--test dispatch", "--test ../dispatch"),
        data.replace("error: test failed", "unrelated suite\nerror: test failed"),
    ] {
        assert_eq!(failed_cases(bad.as_bytes()), None);
    }
}
#[test]
fn diagnostic_size_is_bounded_but_total_failures_survive() {
    let mut log = "failures:\n".to_owned();
    for i in 0..45 {
        log.push_str(&format!("    module::test_{i}\n"));
    }
    log.push_str("\ntest result: FAILED. 0 passed; 45 failed; 0 ignored;\n\nerror: test failed, to rerun pass `--lib`");
    let result = failed_cases(log.as_bytes()).unwrap();
    assert_eq!(result["omitted"], 13);
    assert_eq!(result["failed"], 45);
    assert_eq!(result["cases"].as_array().unwrap().len(), 32);
    assert_eq!(result["target"], json!({"package":null,"kind":"lib"}));
}
