//! CLI parsing checks for hello configuration.

use crate::hello_service::parse_args;

#[test]
fn parse_args_validates_inputs() {
    let args = vec![
        "--bind".into(),
        "127.0.0.1:9090".into(),
        "--release-id".into(),
        "rel-1".into(),
    ];
    let cfg = parse_args(&args).unwrap();
    assert_eq!(cfg.bind_addr, "127.0.0.1:9090".parse().unwrap());
    assert_eq!(cfg.release_id, "rel-1");
    assert!(parse_args(&["--unknown".into()]).is_err());
}
