use super::super::protected::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
#[test]
fn private_input_rejects_links_wrong_owner_and_size_before_content_use() {
    let root = std::env::temp_dir().join(format!("verifier-read-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let file = root.join("input");
    fs::write(&file, b"captured").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let uid = nix::unistd::geteuid().as_raw();
    assert_eq!(read_owned(&file, uid, 8).unwrap(), b"captured");
    assert!(read_owned(&file, uid + 1, 8).is_err());
    assert!(read_owned(&file, uid, 7).is_err());
    let link = root.join("hard");
    fs::hard_link(&file, &link).unwrap();
    assert!(read_owned(&file, uid, 8).is_err());
    fs::remove_file(link).unwrap();
    let link = root.join("symbolic");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(read_owned(&link, uid, 8).is_err());
    let dir = root.join("dir");
    std::os::unix::fs::symlink(&root, &dir).unwrap();
    assert!(read_owned(&dir.join("input"), uid, 8).is_err());
    fs::remove_dir_all(root).unwrap();
}
