use super::*;

#[test]
fn limits_and_configs_validate() {
    assert!(SourceLimits::new(0, 1, 1, 1).is_err());
    assert!(SourceLimits::new(1, 1, 1, 601).is_err());
    assert!(GitSourceConfig::new(
        PathBuf::from("relative"),
        "main".to_string(),
        SourceLimits::default()
    )
    .is_err());
    assert!(GitSourceConfig::new(
        PathBuf::from("/repo"),
        "-flag".to_string(),
        SourceLimits::default()
    )
    .is_err());
    assert!(GitSourceConfig::new(
        PathBuf::from("/repo"),
        "main".to_string(),
        SourceLimits::default()
    )
    .is_ok());
}

#[test]
fn memory_source_hashes_and_rejects_conflicts() {
    let config = MemorySourceConfig::new(
        vec![("a.txt".to_string(), "100644".to_string(), b"hello".to_vec())],
        SourceLimits::default(),
    )
    .unwrap();
    let manifest = MemoryArtifactSource { config }.acquire().unwrap();
    assert_eq!(manifest.entries.len(), 1);
    assert_eq!(
        manifest.entries[0].sha256,
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
    assert!(MemorySourceConfig::new(
        vec![
            ("a".to_string(), "100644".to_string(), b"x".to_vec()),
            ("a/b".to_string(), "100644".to_string(), b"y".to_vec()),
        ],
        SourceLimits::default()
    )
    .is_err());
}

#[test]
fn directory_source_reads_a_tree() {
    let root = std::env::temp_dir().join(format!("forge-artifact-source-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("a.txt"), b"hello").unwrap();
    std::fs::write(root.join("sub/b.txt"), b"world!").unwrap();
    let config = DirectorySourceConfig::new(root.clone(), SourceLimits::default()).unwrap();
    let manifest = DirectoryArtifactSource { config }.acquire().unwrap();
    let paths: Vec<&str> = manifest
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(paths, ["a.txt", "sub/b.txt"]);
    let _ = std::fs::remove_dir_all(&root);
}
