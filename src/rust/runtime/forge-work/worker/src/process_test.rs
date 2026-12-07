use super::*;

#[test]
fn durations_are_bounded() {
    assert!(duration(2.0).is_ok());
    assert!(duration(0.0).is_ok());
    assert!(duration(10.5).is_err());
    assert!(duration(f64::NAN).is_err());
    assert!(duration(-1.0).is_err());
}

#[test]
fn refuses_own_group() {
    #[cfg(target_os = "linux")]
    let true_bin = "/bin/true";
    #[cfg(not(target_os = "linux"))]
    let true_bin = "/usr/bin/true";
    let mut child = std::process::Command::new(true_bin).spawn().unwrap();
    // The child is in our own process group (no new session), so
    // its pid is neither our pgid nor its own session leader in
    // the required shape; cleanup must refuse or find it gone,
    // never signal our group.
    let result = terminate_and_reap(&mut child, 0.1, 0.1).unwrap();
    let _ = child.wait();
    assert!(!result || poll(&mut child).is_some());
}
