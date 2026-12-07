//! Unit tests for private transfer writer-lock ownership.

use crate::fs::private_transfer::WriterLock;
use std::fs::File;

#[test]
fn writer_scope_releases_ownership_while_an_inherited_descriptor_is_still_open() {
    let (fd, path) =
        nix::unistd::mkstemp(&std::env::temp_dir().join("forge-transfer-XXXXXX")).unwrap();
    let first = File::from(fd);
    let second = File::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let inherited = first.try_clone().unwrap();
    let writer = WriterLock::acquire(&first).unwrap();
    assert!(WriterLock::acquire(&second).is_err());
    drop(writer);
    let next = WriterLock::acquire(&second).expect("completed writer relinquishes the lock");
    drop(inherited);
    assert!(WriterLock::acquire(&first).is_err());
    drop(next);
    assert!(WriterLock::acquire(&first).is_ok());
}
