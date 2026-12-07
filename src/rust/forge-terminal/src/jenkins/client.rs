//! File configuration and the admitted Jenkins client.
//! The factory stages a fixed path without reading files. The first admitted
//! prepared operation acquires the configured native client; successful
//! construction is reused for this application, with no automatic request retry.
use forge_core::bootstrap::{PreparedGroup, Registry};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_ci_common::{Config, Credentials, Error, HttpClient, Request, Response};
use serde::Deserialize;
use std::{
    cell::OnceCell,
    convert::Infallible,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone)]
struct SelectedFactory {
    path: PathBuf,
}
impl Factory<ConfiguredClient> for SelectedFactory {
    type Error = Infallible;
    fn create(&self) -> Result<ConfiguredClient, Infallible> {
        Ok(ConfiguredClient {
            path: self.path.clone(),
            ready: OnceCell::new(),
        })
    }
}

pub(crate) struct ConfiguredClient {
    path: PathBuf,
    ready: OnceCell<HttpClient>,
}

/// Typed bootstrap selection. Help/discovery performs no config or credential I/O.
pub(crate) fn configured(path: PathBuf) -> Result<ConfiguredClient, String> {
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map_err(|_| "cannot resolve Jenkins configuration path")?
            .join(path)
    };
    let group = PreparedGroup::new(
        "terminal.jenkins",
        &["terminal.jenkins.client"],
        &[],
        SelectedFactory { path },
    )
    .map_err(|_| "invalid Jenkins startup selection")?;
    let ((), factory) = Registry::new()
        .register(group)
        .map_err(|_| "Jenkins startup registration failed")?
        .freeze()
        .map_err(|_| "Jenkins startup validation failed")?
        .into_factories();
    Ok(factory.create().unwrap_or_else(|never| match never {}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    endpoint: String,
    username: String,
    token_file: PathBuf,
    #[serde(default)]
    allow_mutations: bool,
    #[serde(default)]
    observed_parameters: Vec<String>,
    #[serde(default = "default_timeout")]
    timeout_seconds: u64,
    #[serde(default = "default_body_limit")]
    max_response_bytes: usize,
}
fn default_timeout() -> u64 {
    10
}
fn default_body_limit() -> usize {
    1024 * 1024
}

fn read_bounded(path: &Path, max: usize, private: bool) -> Result<Vec<u8>, Error> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO must not block before descriptor metadata can reject it.
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| Error::Configuration)?;
    let metadata = file.metadata().map_err(|_| Error::Configuration)?;
    if !metadata.is_file() || metadata.len() > max as u64 {
        return Err(Error::Configuration);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = nix::unistd::Uid::effective().as_raw();
        let unsafe_mode = if private {
            metadata.mode() & 0o077 != 0
        } else {
            metadata.mode() & 0o022 != 0
        };
        if unsafe_mode
            || (metadata.uid() != owner && !(metadata.uid() == 0 && !private))
            || (private && metadata.nlink() != 1)
        {
            return Err(Error::Configuration);
        }
    }
    #[cfg(not(unix))]
    if private {
        // This slice does not verify Windows credential ACLs. Fail closed until
        // a platform-specific credential source is selected by the host.
        return Err(Error::Configuration);
    }
    let mut bytes = Vec::new();
    file.take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Configuration)?;
    if bytes.len() > max {
        return Err(Error::Configuration);
    }
    Ok(bytes)
}

impl ConfiguredClient {
    fn acquire(&self) -> Result<&HttpClient, Error> {
        if let Some(client) = self.ready.get() {
            return Ok(client);
        }
        let input = read_bounded(&self.path, 16 * 1024, false)?;
        let selected: FileConfig =
            serde_json::from_slice(&input).map_err(|_| Error::Configuration)?;
        let token_path = if selected.token_file.is_absolute() {
            selected.token_file
        } else {
            self.path
                .parent()
                .ok_or(Error::Configuration)?
                .join(selected.token_file)
        };
        let raw_token = read_bounded(&token_path, 4096, true)?;
        let token = std::str::from_utf8(&raw_token)
            .map_err(|_| Error::Configuration)?
            .trim_end_matches(['\r', '\n']);
        let credentials = Credentials::new(selected.username, token)?;
        let config = Config::new(selected.endpoint)?
            .with_mutations(selected.allow_mutations)
            .with_observed_parameters(selected.observed_parameters)?
            .with_limits(
                Duration::from_secs(selected.timeout_seconds),
                selected.max_response_bytes,
            )?;
        // Configuration is now available through this admitted I/O boundary.
        // Explicit construction preserves the fixed native implementation; no
        // runtime/global registry or request-selected provider is consulted.
        let client = forge_ci_common::http::factory(config, credentials)?.create()?;
        self.ready.set(client).map_err(|_| Error::Configuration)?;
        self.ready.get().ok_or(Error::Configuration)
    }
}
impl IoClient for ConfiguredClient {
    type Request = Request;
    type Response = Response;
    type Error = Error;
    fn execute(&self, request: Request) -> Result<Response, Error> {
        request.validate()?;
        self.acquire()?.execute(request)
    }
}
