use std::sync::Arc;

use crate::{FoundationError, SingletonProvider, Slot};

trait Tag: Send + Sync {
    fn read(&self) -> String;
}
struct Empty;
impl Tag for Empty {
    fn read(&self) -> String {
        String::new()
    }
}
fn empty() -> Result<Arc<dyn Tag>, FoundationError> {
    Ok(Arc::new(Empty))
}

#[test]
fn a_defaulted_slot_still_provides_the_empty_implementation() {
    let slot: Slot<dyn Tag> =
        Slot::defaulted(Arc::new(SingletonProvider::from_factory(&empty).unwrap()));
    assert!(slot.is_default() && !slot.is_bound());
    assert_eq!(slot.provider().unwrap().provide().unwrap().read(), "");
}

#[test]
fn an_unbound_slot_names_its_port() {
    let slot: Slot<dyn Tag> = Slot::unbound("Tag");
    assert_eq!(
        slot.provider().err(),
        Some(FoundationError::Unbound { port: "Tag" })
    );
}
