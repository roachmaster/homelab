use super::command::decode;
#[cfg(feature = "disk")]
use crate::CommandKind;
use crate::{Command, CommandInfo};
use std::ffi::OsString;

/// A deliberately non-shell session grammar. Command then literal remainder.
/// Leading/trailing whitespace is trimmed; quotes/backslashes are path bytes.
pub fn session_arguments(line: &str) -> Vec<OsString> {
    let line = line.trim();
    if line.is_empty() {
        return Vec::new();
    }
    let Some((name, rest)) = line.split_once(char::is_whitespace) else {
        return vec![OsString::from(line)];
    };
    let rest = rest.trim();
    let mut args = vec![OsString::from(name)];
    if rest.is_empty() {
        return args;
    }
    args.push(OsString::from(rest));
    args
}

/// Session-only option splitting follows the selected registered kind, not a
/// separate destination catalog. All other remainders stay literal path text.
pub fn decode_session(info: &CommandInfo, args: &[OsString]) -> Result<Command, String> {
    #[cfg(feature = "jenkins")]
    if crate::terminal::jenkins::is_jenkins(info.kind) {
        let mut words = Vec::new();
        for arg in args {
            words.extend(
                arg.to_str()
                    .ok_or("Jenkins arguments must be UTF-8")?
                    .split_whitespace()
                    .map(OsString::from),
            );
        }
        return decode(info, &words);
    }
    #[cfg(feature = "jobs")]
    if crate::terminal::jobs::is_job(info.kind) {
        let mut words = Vec::new();
        for arg in args {
            words.extend(
                arg.to_str()
                    .ok_or("job arguments must be UTF-8")?
                    .split_whitespace()
                    .map(OsString::from),
            );
        }
        return decode(info, &words);
    }
    #[cfg(feature = "disk")]
    if info.kind == CommandKind::DiskPermissions && args.len() == 1 {
        if let Some(text) = args[0].to_str() {
            if let Some((flag, path)) = text.split_once(char::is_whitespace) {
                if flag == "--no-follow" {
                    return decode(
                        info,
                        &[OsString::from(flag), OsString::from(path.trim_start())],
                    );
                }
            }
        }
    }
    decode(info, args)
}
