//! Translate a small command grammar to fixed argv vectors for
//! fixture tests (command_policy.py).
//!
//! The tokenizer mirrors shlex with punctuation_chars="|;&<>()" in
//! POSIX mode. Commands containing $, ` or \ are rejected before
//! lexing, exactly as upstream, so the lexer's escape paths are
//! unreachable in practice.

use forge_core::io_client::IoClient;
use forge_process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy, UnixCredentials,
};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError(pub String);

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CommandError {}

fn error(message: &str) -> CommandError {
    CommandError(message.to_string())
}

const PUNCTUATION: &str = "|;&<>()";

fn tokenize(command: &str) -> Result<Vec<String>, CommandError> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_punct: Option<bool> = None;
    let mut chars = command.chars();
    let flush = |tokens: &mut Vec<String>, current: &mut String, kind: &mut Option<bool>| {
        if kind.is_some() {
            tokens.push(std::mem::take(current));
            *kind = None;
        }
    };
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            flush(&mut tokens, &mut current, &mut current_punct);
            continue;
        }
        if c == '\'' || c == '"' {
            if current_punct == Some(true) {
                flush(&mut tokens, &mut current, &mut current_punct);
            }
            current_punct = Some(false);
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == c {
                    closed = true;
                    break;
                }
                current.push(inner);
            }
            if !closed {
                return Err(error("Invalid command quoting"));
            }
            continue;
        }
        if PUNCTUATION.contains(c) {
            if current_punct == Some(false) {
                flush(&mut tokens, &mut current, &mut current_punct);
            }
            current_punct = Some(true);
            current.push(c);
            continue;
        }
        if current_punct == Some(true) {
            flush(&mut tokens, &mut current, &mut current_punct);
        }
        current_punct = Some(false);
        current.push(c);
    }
    flush(&mut tokens, &mut current, &mut current_punct);
    Ok(tokens)
}

pub fn parse_command(command: &str, files: &[String]) -> Result<Vec<Vec<String>>, CommandError> {
    if command.is_empty()
        || command.chars().count() > 512
        || command.chars().any(|c| matches!(c, '\r' | '\n' | '\0'))
    {
        return Err(error("Expected one command line"));
    }
    if command.chars().any(|c| matches!(c, '$' | '`' | '\\')) {
        return Err(error(
            "Shell expansions and escapes are outside the fixture grammar",
        ));
    }
    let tokens = tokenize(command)?;
    if tokens.iter().filter(|token| token.as_str() == "|").count() > 1 {
        return Err(error("Only one pipe is supported"));
    }
    if let Some(split) = tokens.iter().position(|token| token == "|") {
        if tokens[split + 1..] != ["uniq".to_string()] {
            return Err(error("The supported pipe target is uniq"));
        }
        return Ok(vec![
            file_command(&tokens[..split], files)?,
            vec!["/usr/bin/uniq".to_string()],
        ]);
    }
    Ok(vec![file_command(&tokens, files)?])
}

fn is_grep_flag(flag: &str) -> bool {
    flag.len() >= 2 && flag.starts_with('-') && flag[1..].chars().all(|c| matches!(c, 'F' | 'n'))
}

fn is_grep_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.chars().count() <= 80
        && pattern
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | ':' | '-'))
}

fn cut_arguments(joined: &str) -> Option<String> {
    // -d ?(,) -f ?([1-9]) over the space-joined options.
    let rest = joined.strip_prefix("-d")?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    let rest = rest.strip_prefix(',')?;
    let rest = rest.strip_prefix(" -f")?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    if rest.len() == 1 && rest.chars().all(|c| c.is_ascii_digit() && c != '0') {
        Some(rest.to_string())
    } else {
        None
    }
}

pub fn file_command(tokens: &[String], files: &[String]) -> Result<Vec<String>, CommandError> {
    if tokens.len() < 2 || !files.contains(tokens.last().unwrap()) {
        return Err(error("Expected one fixture filename"));
    }
    let name = tokens[0].as_str();
    let options = &tokens[1..tokens.len() - 1];
    let filename = tokens.last().unwrap().clone();
    if name == "wc" && (options == ["-l".to_string()] || options == ["--lines".to_string()]) {
        return Ok(vec![
            "/usr/bin/wc".to_string(),
            "-l".to_string(),
            "--".to_string(),
            filename,
        ]);
    }
    if name == "sort"
        && (options.is_empty()
            || options == ["-u".to_string()]
            || options == ["--unique".to_string()])
    {
        let mut argv = vec!["/usr/bin/sort".to_string()];
        if !options.is_empty() {
            argv.push("-u".to_string());
        }
        argv.push("--".to_string());
        argv.push(filename);
        return Ok(argv);
    }
    if name == "head" && options.len() == 2 && options[0] == "-n" && {
        let value = &options[1];
        (value.len() == 1 || value.len() == 2)
            && value.chars().all(|c| c.is_ascii_digit())
            && !value.starts_with('0')
    } {
        return Ok(vec![
            "/usr/bin/head".to_string(),
            "-n".to_string(),
            options[1].clone(),
            "--".to_string(),
            filename,
        ]);
    }
    if name == "grep" && !options.is_empty() {
        let (flags, pattern) = options.split_at(options.len() - 1);
        let mut flags: Vec<String> = flags.to_vec();
        if flags.last().map(String::as_str) == Some("--") {
            flags.pop();
        }
        if flags.iter().all(|flag| is_grep_flag(flag)) && is_grep_pattern(&pattern[0]) {
            let mut argv = vec!["/usr/bin/grep".to_string()];
            argv.extend(flags);
            argv.push("--".to_string());
            argv.push(pattern[0].clone());
            argv.push(filename);
            return Ok(argv);
        }
    }
    if name == "cut" {
        if let Some(field) = cut_arguments(&options.join(" ")) {
            return Ok(vec![
                "/usr/bin/cut".to_string(),
                "-d".to_string(),
                ",".to_string(),
                "-f".to_string(),
                field,
                "--".to_string(),
                filename,
            ]);
        }
    }
    Err(error("Unsupported command or arguments"))
}

#[derive(Debug)]
pub enum ExecuteError {
    Timeout,
    Io(std::io::Error),
}

/// Build the universal `forge-process` request for one stage of an agent-driver
/// fixture pipeline.
pub fn stage_request(
    argv: &[String],
    directory: &Path,
    uid: u32,
    gid: u32,
    stdin_bytes: Vec<u8>,
) -> ProcessRequest {
    ProcessRequest {
        argv: argv.to_vec(),
        cwd: Some(directory.to_path_buf()),
        env: EnvPolicy::Cleared {
            retain: Vec::new(),
            set: BTreeMap::from([
                ("PATH".to_string(), "/usr/bin:/bin".to_string()),
                ("LC_ALL".to_string(), "C".to_string()),
                ("HOME".to_string(), "/nonexistent".to_string()),
            ]),
        },
        stdin: StdinPolicy::Bytes(stdin_bytes),
        stdio: StdioPolicy::Capture {
            max_stdout: None,
            max_stderr: None,
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(5)),
        teardown: TeardownPolicy::KillChild,
        credentials: Some(UnixCredentials::uid_gid_only(uid, gid)),
    }
}

/// Execute the argv pipeline through any universal `forge-process` `IoClient`.
pub fn execute_with<C>(
    client: &C,
    commands: &[Vec<String>],
    directory: &Path,
    uid: u32,
    gid: u32,
) -> Result<(i32, String, String), ExecuteError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    let mut previous: Vec<u8> = Vec::new();
    for argv in commands {
        let req = stage_request(argv, directory, uid, gid, previous);
        let response = client.execute(req).map_err(|err| match err {
            ProcessError::TimedOut { .. } => ExecuteError::Timeout,
            other => ExecuteError::Io(std::io::Error::other(other.to_string())),
        })?;
        let code = response.status.code_or_neg_signal();
        if code != 0 {
            return Ok((
                code,
                String::from_utf8_lossy(&response.stdout).into_owned(),
                String::from_utf8_lossy(&response.stderr).into_owned(),
            ));
        }
        previous = response.stdout;
    }
    Ok((
        0,
        String::from_utf8_lossy(&previous).into_owned(),
        String::new(),
    ))
}

/// Run the argv pipeline as (uid, gid) in directory, feeding each
/// stage the previous stage's stdout (execute in command_policy.py).
/// Supplementary groups are not cleared (expressed via
/// `UnixCredentials::clear_supplementary_groups: false`).
pub fn execute(
    commands: &[Vec<String>],
    directory: &Path,
    uid: u32,
    gid: u32,
) -> Result<(i32, String, String), ExecuteError> {
    execute_with(
        &SystemProcessClient::default(),
        commands,
        directory,
        uid,
        gid,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<String> {
        vec!["notes.txt".to_string(), "names.txt".to_string()]
    }

    #[test]
    fn grammar_translations() {
        assert_eq!(
            parse_command("wc -l notes.txt", &files()).unwrap(),
            vec![vec!["/usr/bin/wc", "-l", "--", "notes.txt"]]
        );
        assert_eq!(
            parse_command("sort -u names.txt | uniq", &files()).unwrap(),
            vec![
                vec!["/usr/bin/sort", "-u", "--", "names.txt"],
                vec!["/usr/bin/uniq"]
            ]
        );
        assert_eq!(
            parse_command("grep -n 'beta: 1' names.txt", &files()).unwrap(),
            vec![vec!["/usr/bin/grep", "-n", "--", "beta: 1", "names.txt"]]
        );
        assert_eq!(
            parse_command("cut -d, -f2 names.txt", &files()).unwrap(),
            vec![vec![
                "/usr/bin/cut",
                "-d",
                ",",
                "-f",
                "2",
                "--",
                "names.txt"
            ]]
        );
        assert_eq!(
            parse_command("head -n 12 notes.txt", &files()).unwrap(),
            vec![vec!["/usr/bin/head", "-n", "12", "--", "notes.txt"]]
        );
    }

    #[test]
    fn grammar_rejections() {
        assert!(parse_command("wc -l notes.txt; rm x", &files()).is_err());
        assert!(parse_command("wc -l $HOME", &files()).is_err());
        assert!(parse_command("wc -l other.txt", &files()).is_err());
        assert!(parse_command("sort names.txt | sort", &files()).is_err());
        assert!(parse_command("head -n 0 notes.txt", &files()).is_err());
        assert!(parse_command("grep -x beta names.txt", &files()).is_err());
    }

    #[test]
    fn execute_runs_pipeline() {
        let directory =
            std::env::temp_dir().join(format!("forge-driver-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("names.txt"), "beta\nalpha\nbeta\n").unwrap();
        let commands = parse_command("sort names.txt | uniq", &files()).unwrap();
        let (code, stdout, _) = execute(
            &commands,
            &directory,
            nix::unistd::geteuid().as_raw(),
            nix::unistd::getegid().as_raw(),
        )
        .unwrap();
        assert_eq!(code, 0);
        assert_eq!(stdout, "alpha\nbeta\n");
        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn execute_with_translates_pipeline_and_credentials_over_memory_client() {
        let double = forge_process::boot::memory::MemoryProcessClient::new();
        double.push_exit(0, b"alpha\nbeta\nbeta\n", b"");
        double.push_exit(0, b"alpha\nbeta\n", b"");
        double.push_timeout(Duration::from_secs(5), true);

        let cmds = parse_command("sort names.txt | uniq", &files()).unwrap();
        let (code, stdout, stderr) =
            execute_with(&double, &cmds, Path::new("/tmp/fixture"), 1000, 1000).unwrap();
        assert_eq!(code, 0);
        assert_eq!(stdout, "alpha\nbeta\n");
        assert!(stderr.is_empty());

        let err = execute_with(&double, &cmds[..1], Path::new("/tmp/fixture"), 1000, 1000);
        assert!(matches!(err, Err(ExecuteError::Timeout)));

        let recorded = double.recorded_requests();
        assert_eq!(recorded.len(), 3);
        assert_eq!(recorded[0].argv, vec!["/usr/bin/sort", "--", "names.txt"]);
        assert_eq!(recorded[0].stdin, StdinPolicy::Bytes(Vec::new()));
        assert_eq!(
            recorded[0].credentials,
            Some(UnixCredentials {
                uid: 1000,
                gid: 1000,
                clear_supplementary_groups: false,
            })
        );
        assert_eq!(
            recorded[1].stdin,
            StdinPolicy::Bytes(b"alpha\nbeta\nbeta\n".to_vec())
        );
        assert_eq!(
            recorded[1].timeout,
            TimeoutPolicy::Bounded(Duration::from_secs(5))
        );
    }
}
