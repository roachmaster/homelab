use super::*;

#[test]
fn shell_word_splitter_preserves_quotes_and_rejects_unterminated() {
    assert_eq!(
        split_shell_words(r#"--config "my file.toml" 'a b' c\ d"#).unwrap(),
        vec!["--config", "my file.toml", "a b", "c d"]
    );
    assert!(split_shell_words(r#"--config "unclosed"#).is_err());
    assert!(split_shell_words("--config 'unclosed").is_err());
}
