//! Task detail projection and rejection of unsupported values.

use super::*;
#[test]
fn quota_summary_hides_native_error_fingerprint_and_preserves_fixed_text() {
    let encoded=format!("Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=600 error={}]","a".repeat(64));
    assert_eq!(
        public_attempt_summary(&encoded),
        "Provider quota exhausted; reset reported in 600 seconds."
    );
    assert_eq!(
        public_attempt_summary("Fixed legacy result"),
        "Fixed legacy result"
    );
}
