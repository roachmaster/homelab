use super::*;

#[test]
fn cases_yaml_parses_block_scalars() {
    let directory = std::env::temp_dir().join(format!("forge-driver-cases-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("cases.yaml");
    std::fs::write(
        &path,
        "- id: count-lines\n  task: Print the line count.\n  files:\n    notes.txt: |\n      plan\n      forge\n  reference: wc -l notes.txt\n  stdout: \"2 notes.txt\\n\"\n",
    )
    .unwrap();
    let cases = load_cases(&path).unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].files["notes.txt"], "plan\nforge\n");
    assert_eq!(cases[0].stdout, "2 notes.txt\n");
    let fixtures = directory.join("fixtures");
    std::fs::create_dir(&fixtures).unwrap();
    check_fixtures(
        &cases,
        &fixtures,
        (
            nix::unistd::geteuid().as_raw(),
            nix::unistd::getegid().as_raw(),
        ),
    )
    .unwrap();
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn stamp_shape() {
    let stamp = utc_stamp();
    assert_eq!(stamp.len(), 16);
    assert!(stamp.ends_with('Z'));
}
