//! Exercise no-replace publication and crash retry on a disposable filesystem.
use super::*;
use std::sync::{Arc, Barrier};

#[test]
fn publication_never_exposes_a_mix_of_two_writers_or_overwrites_an_existing_directory() {
    let f = ScopedFs::open("immutable-release");
    let dst = f.scope.join("complete");
    let gate = Arc::new(Barrier::new(2));
    std::thread::scope(|threads| {
        let mut joins = Vec::new();
        for label in ["first", "second"] {
            let src = f.fresh_dir(label);
            fs::create_dir(src.join("bin")).unwrap();
            fs::write(src.join("bin/role"), label).unwrap();
            fs::write(src.join("manifest"), label).unwrap();
            let gate = gate.clone();
            let dst = dst.clone();
            let fs = f.client.clone();
            joins.push(threads.spawn(move || {
                gate.wait();
                let done = fs.execute(FsRequest::PublishDirectory {
                    from: src.clone(),
                    to: dst,
                });
                (src, label, done)
            }));
        }
        let results: Vec<_> = joins.into_iter().map(|j| j.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|(_, _, r)| r.is_ok()).count(), 1);
        for (src, label, r) in results {
            if r.is_ok() {
                assert!(!src.exists());
                assert_eq!(fs::read_to_string(dst.join("manifest")).unwrap(), label);
                assert_eq!(fs::read_to_string(dst.join("bin/role")).unwrap(), label);
            } else {
                assert_eq!(fs::read_to_string(src.join("manifest")).unwrap(), label);
            }
        }
    });
    let empty = f.fresh_dir("existing-empty");
    let replacement = f.fresh_dir("replacement");
    assert!(f
        .client
        .execute(FsRequest::PublishDirectory {
            from: replacement.clone(),
            to: empty.clone()
        })
        .is_err());
    assert!(empty.is_dir() && replacement.is_dir());
}

#[test]
fn links_and_outside_destinations_refuse_publication_before_rename() {
    let f = ScopedFs::open("immutable-refusal");
    let src = f.fresh_dir("stage");
    let outside = f.scope.join("independent");
    fs::write(&outside, "retain").unwrap();
    let dst = f.scope.join("published");
    let publish = |to: PathBuf| {
        f.client.execute(FsRequest::PublishDirectory {
            from: src.clone(),
            to,
        })
    };
    symlink(&outside, src.join("asset")).unwrap();
    assert!(publish(dst.clone()).is_err());
    fs::remove_file(src.join("asset")).unwrap();
    fs::hard_link(&outside, src.join("asset")).unwrap();
    assert!(publish(dst.clone()).is_err());
    fs::remove_file(src.join("asset")).unwrap();
    assert!(publish(f.scope.join("nested/release")).is_err());
    assert_eq!(fs::read_to_string(outside).unwrap(), "retain");
    assert!(!dst.exists() && src.is_dir());
}

#[test]
fn confirmation_flushes_the_existing_tree_and_rejects_a_substituted_leaf() {
    let f = ScopedFs::open("immutable-confirm");
    let src = f.fresh_dir("stage");
    fs::write(src.join("manifest"), "verified").unwrap();
    let dst = f.scope.join("release");
    f.client
        .execute(FsRequest::PublishDirectory {
            from: src,
            to: dst.clone(),
        })
        .unwrap();
    f.client
        .execute(FsRequest::ConfirmDirectoryPublication(dst.clone()))
        .unwrap();
    fs::remove_file(dst.join("manifest")).unwrap();
    symlink(f.scope.join("foreign"), dst.join("manifest")).unwrap();
    assert!(f
        .client
        .execute(FsRequest::ConfirmDirectoryPublication(dst))
        .is_err());
    assert!(f
        .client
        .execute(FsRequest::CreateProtectedStaging {
            parent: f.scope.clone()
        })
        .is_err());
}
