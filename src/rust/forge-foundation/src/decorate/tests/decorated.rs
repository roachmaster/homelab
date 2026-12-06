use std::sync::Arc;

use crate::{CallLog, Decorated, Decorator, FoundationError, Provide, SingletonProvider};

trait Greet: Send + Sync {
    fn greet(&self) -> String;
}
struct Plain;
impl Greet for Plain {
    fn greet(&self) -> String {
        "hi".into()
    }
}
struct Counted {
    inner: Arc<dyn Greet>,
    log: CallLog,
}
impl Greet for Counted {
    fn greet(&self) -> String {
        self.log.record();
        self.inner.greet()
    }
}
struct Counting(CallLog);
impl Decorator<dyn Greet> for Counting {
    fn wrap(&self, inner: Arc<dyn Greet>) -> Arc<dyn Greet> {
        Arc::new(Counted {
            inner,
            log: self.0.clone(),
        })
    }
}
fn plain() -> Result<Arc<dyn Greet>, FoundationError> {
    Ok(Arc::new(Plain))
}

#[test]
fn a_decorated_singleton_is_still_one_instance() {
    let log = CallLog::default();
    let provider =
        SingletonProvider::from_factory(&Decorated::new(plain, Counting(log.clone()))).unwrap();
    let (a, b) = (provider.provide().unwrap(), provider.provide().unwrap());
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!((a.greet(), b.greet()), ("hi".into(), "hi".into()));
    assert_eq!(log.calls(), 2);
}
