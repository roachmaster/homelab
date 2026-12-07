use crate::terminal::help::HELP_OPTION;
use crate::LocalConfig;
use std::ffi::OsString;
#[cfg(feature = "disk")]
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Help,
    Session,
    Command(Vec<OsString>),
}
#[derive(Debug)]
pub struct Options {
    pub node_id: String,
    #[cfg(feature = "jobs")]
    pub jobs: bool,
    pub mode: Mode,
    #[cfg(feature = "terminal-jenkins")]
    pub jenkins_config: Option<std::path::PathBuf>,
    #[cfg(feature = "disk")]
    pub directory: Option<PathBuf>,
    #[cfg(feature = "disk")]
    pub disk: bool,
}

impl Options {
    /// Only the adapter resolves an explicit relative startup path/current cwd.
    /// Modules and registrars receive a typed absolute directory afterwards.
    pub fn into_config(self) -> std::io::Result<(LocalConfig, Mode)> {
        #[cfg(feature = "disk")]
        let disk_directory = if self.disk {
            let selected = self.directory.unwrap_or_else(|| PathBuf::from("."));
            Some(if selected.is_absolute() {
                selected
            } else {
                std::env::current_dir()?.join(selected)
            })
        } else {
            None
        };
        Ok((
            LocalConfig {
                node_id: self.node_id,
                #[cfg(feature = "disk")]
                disk_directory,
            },
            self.mode,
        ))
    }
}

pub fn parse_options(args: Vec<OsString>) -> Result<Options, String> {
    let mut args = args.into_iter();
    let mut options = Options {
        node_id: "local".into(),
        #[cfg(feature = "jobs")]
        jobs: true,
        mode: Mode::Help,
        #[cfg(feature = "terminal-jenkins")]
        jenkins_config: None,
        #[cfg(feature = "disk")]
        directory: None,
        #[cfg(feature = "disk")]
        disk: true,
    };
    let mut node_seen = false;
    let mut jobs_seen = false;
    #[cfg(feature = "disk")]
    let mut disk_seen = false;
    while let Some(argument) = args.next() {
        if argument == "--node-id" {
            if node_seen {
                return Err("--node-id was supplied twice".into());
            }
            node_seen = true;
            options.node_id = args
                .next()
                .ok_or("--node-id needs a value")?
                .into_string()
                .map_err(|_| "--node-id must be UTF-8")?;
        } else if argument == "--jenkins-config" {
            #[cfg(feature = "terminal-jenkins")]
            {
                if options.jenkins_config.is_some() {
                    return Err("--jenkins-config was supplied twice".into());
                }
                let value = args.next().ok_or("--jenkins-config needs a path")?;
                if value.is_empty() {
                    return Err("--jenkins-config needs a nonempty path".into());
                }
                options.jenkins_config = Some(std::path::PathBuf::from(value));
            }
            #[cfg(not(feature = "terminal-jenkins"))]
            return Err(
                "--jenkins-config is unavailable: this binary was built without jenkins".into(),
            );
        } else if argument == "--no-jobs" {
            if jobs_seen {
                return Err("--no-jobs was supplied twice".into());
            }
            jobs_seen = true;
            #[cfg(feature = "jobs")]
            {
                options.jobs = false;
            }
        } else if argument == "--cwd" {
            #[cfg(feature = "disk")]
            {
                if options.directory.is_some() {
                    return Err("--cwd was supplied twice".into());
                }
                if !options.disk {
                    return Err("--cwd conflicts with --no-disk".into());
                }
                options.directory = Some(PathBuf::from(args.next().ok_or("--cwd needs a path")?));
            }
            #[cfg(not(feature = "disk"))]
            return Err("--cwd is unavailable: this binary was built without disk".into());
        } else if argument == "--no-disk" {
            #[cfg(feature = "disk")]
            {
                if disk_seen {
                    return Err("--no-disk was supplied twice".into());
                }
                if options.directory.is_some() {
                    return Err("--no-disk conflicts with --cwd".into());
                }
                disk_seen = true;
                options.disk = false;
            }
            // A node-only build already has no disk; this switch is idempotent.
        } else if argument == "--session" || HELP_OPTION.matches(argument.as_os_str()) {
            options.mode = if argument == "--session" {
                Mode::Session
            } else {
                Mode::Help
            };
            if args.next().is_some() {
                return Err("--help/-h/--session must end the startup options".into());
            }
            return Ok(options);
        } else {
            if argument.as_encoded_bytes().first() == Some(&b'-') {
                return Err("unknown startup option; use --help".into());
            }
            let mut command = vec![argument];
            command.extend(args);
            options.mode = Mode::Command(command);
            return Ok(options);
        }
    }
    Ok(options)
}
