use super::*;
#[test]
fn release_turns_are_sequential_bounded_and_stop_on_idle_or_failure() {
    let stop = AtomicBool::new(false);
    let mut calls = 0;
    assert!(bounded_release_turns::<()>(&stop, || {
        calls += 1;
        Ok(true)
    })
    .unwrap());
    assert_eq!(calls, 8);
    calls = 0;
    assert!(bounded_release_turns::<()>(&stop, || {
        calls += 1;
        Ok(calls < 4)
    })
    .unwrap());
    assert_eq!(calls, 4);
    calls = 0;
    assert_eq!(
        bounded_release_turns(&stop, || {
            calls += 1;
            if calls == 2 {
                Err("failed")
            } else {
                Ok(true)
            }
        }),
        Err("failed")
    );
    assert_eq!(calls, 2);
    stop.store(true, Ordering::SeqCst);
    assert!(
        !bounded_release_turns::<()>(&stop, || panic!("stopped batch must not claim")).unwrap()
    );
}
