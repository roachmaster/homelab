use forge_core::provider::{Factory, InstanceProvider};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::{
    AssistedFactory, AssistedProvider, FoundationError, LazySingletonProvider, Provide,
    SingletonProvider, TransientProvider,
};

trait Bark: Send + Sync {
    fn bark(&self) -> String;
}
struct Loud(String);
impl Bark for Loud {
    fn bark(&self) -> String {
        self.0.to_uppercase()
    }
}

#[derive(Clone, Default)]
struct Counting(Arc<AtomicUsize>);
impl Factory<Arc<dyn Bark>> for Counting {
    type Error = FoundationError;
    fn create(&self) -> Result<Arc<dyn Bark>, FoundationError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(Loud("woof".into())))
    }
}
impl Counting {
    fn runs(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

struct Named;
impl AssistedFactory<String, dyn Bark> for Named {
    type Error = FoundationError;
    fn create_with(&self, name: String) -> Result<Arc<dyn Bark>, FoundationError> {
        Ok(Arc::new(Loud(name)))
    }
}

struct Broken;
impl Factory<Arc<dyn Bark>> for Broken {
    type Error = &'static str;
    fn create(&self) -> Result<Arc<dyn Bark>, &'static str> {
        Err("no kennel")
    }
}

#[test]
fn singleton_runs_its_factory_once_and_shares() {
    let factory = Counting::default();
    let provider = SingletonProvider::from_factory(&factory).unwrap();
    let (a, b) = (provider.provide().unwrap(), provider.provide().unwrap());
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(factory.runs(), 1);
}

#[test]
fn lazy_singleton_waits_for_the_first_acquire() {
    let factory = Counting::default();
    let provider = LazySingletonProvider::new(factory.clone());
    assert!(!provider.is_initialized());
    assert_eq!(factory.runs(), 0);
    let a = provider.provide().unwrap();
    let b = provider.provide().unwrap();
    assert!(provider.is_initialized());
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(factory.runs(), 1);
}

#[test]
fn lazy_singleton_does_not_cache_a_failure() {
    let provider: LazySingletonProvider<dyn Bark, _> = LazySingletonProvider::new(Broken);
    assert_eq!(
        provider.provide().err(),
        Some(FoundationError::Create("no kennel".into()))
    );
    assert!(!provider.is_initialized());
}

#[test]
fn transient_creates_on_every_acquire() {
    let factory = Counting::default();
    let provider = TransientProvider::new(factory.clone());
    let (a, b) = (provider.provide().unwrap(), provider.provide().unwrap());
    assert!(!Arc::ptr_eq(&a, &b));
    assert_eq!(factory.runs(), 2);
}

#[test]
fn assisted_variants_differ_by_their_runtime_arguments() {
    let provider = AssistedProvider::new(Named);
    let rex = provider.get("rex".into()).unwrap();
    let fido = provider.get("fido".into()).unwrap();
    assert_eq!((rex.bark(), fido.bark()), ("REX".into(), "FIDO".into()));
}

#[test]
fn providers_satisfy_the_forge_core_acquisition_contract() {
    fn twice<P: InstanceProvider<dyn Bark>>(provider: &P) -> (String, String) {
        let a = provider.acquire().ok().unwrap().bark();
        let b = provider.acquire().ok().unwrap().bark();
        (a, b)
    }
    let lazy = LazySingletonProvider::new(Counting::default());
    assert_eq!(twice(&lazy), ("WOOF".into(), "WOOF".into()));
    let transient = TransientProvider::new(Counting::default());
    assert_eq!(twice(&transient).0, "WOOF");
    let singleton = SingletonProvider::from_factory(&Counting::default()).unwrap();
    assert_eq!(twice(&singleton).1, "WOOF");
}
