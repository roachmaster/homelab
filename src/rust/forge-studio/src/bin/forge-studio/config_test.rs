//! Startup configuration for the forge-studio binary.
//! Each fixture path is unique and the owned file is removed on drop.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::{
    config_path, config_path_value, config_port, read_bounded, secret, validate_preview_origin,
    ACCEPTED_HEADERS,
};

const SIZE_ERROR: &str = "configuration size";
const SECRET_ERROR: &str = "invalid Studio secret";
const PORT_ERROR: &str = "invalid Studio port";
const ORIGIN_ERROR: &str = "configure a separate HTTPS preview origin";

struct OwnedFile {
    root: PathBuf,
    path: PathBuf,
}

impl OwnedFile {
    fn write(bytes: &[u8]) -> Self {
        let root =
            std::env::temp_dir().join(format!("forge-studio-config-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .expect("create private fixture directory");
        let owned = Self {
            path: root.join("config"),
            root,
        };
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&owned.path)
            .expect("create fixture");
        file.write_all(bytes).expect("write fixture");
        file.flush().expect("flush fixture");
        drop(file);
        std::fs::set_permissions(&owned.path, std::fs::Permissions::from_mode(0o600))
            .expect("private fixture mode");
        assert_unchanged(&owned, bytes.len() as u64);
        owned
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn mode(&self) -> u32 {
        std::fs::metadata(&self.path)
            .expect("fixture metadata")
            .permissions()
            .mode()
            & 0o777
    }

    fn len(&self) -> u64 {
        std::fs::metadata(&self.path)
            .expect("fixture metadata")
            .len()
    }
}

impl Drop for OwnedFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[track_caller]
fn assert_unchanged(file: &OwnedFile, len: u64) {
    assert_eq!(file.mode(), 0o600, "fixture mode changed");
    assert_eq!(file.len(), len, "fixture size changed");
}

fn letters(len: usize) -> Vec<u8> {
    vec![b'a'; len]
}

#[test]
fn read_bounded_enforces_size_and_keeps_private_mode() {
    let exact = OwnedFile::write(b"abcd");
    assert_eq!(read_bounded(exact.path(), 4).unwrap(), b"abcd");
    assert_unchanged(&exact, 4);

    let over = OwnedFile::write(b"abcde");
    assert_eq!(read_bounded(over.path(), 4).unwrap_err(), SIZE_ERROR);
    assert_unchanged(&over, 5);

    let empty = OwnedFile::write(b"");
    assert_eq!(
        read_bounded(empty.path(), 64 * 1024).unwrap_err(),
        SIZE_ERROR
    );
    assert_unchanged(&empty, 0);

    let at_limit = OwnedFile::write(&vec![b'x'; 64 * 1024]);
    let read = read_bounded(at_limit.path(), 64 * 1024).unwrap();
    assert_eq!(read.len(), 64 * 1024);
    assert!(read.iter().all(|byte| *byte == b'x'));
    assert_unchanged(&at_limit, 64 * 1024);

    let past_limit = OwnedFile::write(&vec![b'y'; 64 * 1024 + 1]);
    assert_eq!(
        read_bounded(past_limit.path(), 64 * 1024).unwrap_err(),
        SIZE_ERROR
    );
    assert_unchanged(&past_limit, (64 * 1024 + 1) as u64);

    let missing = exact.path().with_file_name("missing");
    let missing_error = read_bounded(&missing, 32).unwrap_err();
    let created = missing.exists();
    assert_ne!(missing_error, SIZE_ERROR);
    assert!(!created);
}

#[test]
fn secret_trims_line_endings_and_rejects_invalid_material() {
    let raw = letters(32);
    let file = OwnedFile::write(&raw);
    assert_eq!(secret(file.path()).unwrap(), raw);
    assert_unchanged(&file, 32);

    let mut newline = letters(32);
    newline.push(b'\n');
    let newline_file = OwnedFile::write(&newline);
    assert_eq!(secret(newline_file.path()).unwrap(), letters(32));
    assert_unchanged(&newline_file, 33);

    let mut crlf = letters(32);
    crlf.extend_from_slice(b"\r\n");
    let crlf_file = OwnedFile::write(&crlf);
    assert_eq!(secret(crlf_file.path()).unwrap(), letters(32));

    let mut carriage = letters(32);
    carriage.push(b'\r');
    let carriage_file = OwnedFile::write(&carriage);
    assert_eq!(secret(carriage_file.path()).unwrap(), letters(32));

    let long = OwnedFile::write(&letters(254));
    assert_eq!(secret(long.path()).unwrap(), letters(254));

    let mut edged = letters(254);
    edged.push(b'\n');
    let edged_file = OwnedFile::write(&edged);
    assert_eq!(secret(edged_file.path()).unwrap(), letters(254));

    let short = OwnedFile::write(&letters(31));
    assert_eq!(secret(short.path()).unwrap_err(), SECRET_ERROR);

    let too_long = OwnedFile::write(&letters(255));
    assert_eq!(secret(too_long.path()).unwrap_err(), SECRET_ERROR);

    // read_bounded accepts 256 bytes; secret still rejects trimmed length above 254.
    let at_read_cap = OwnedFile::write(&letters(256));
    assert_eq!(secret(at_read_cap.path()).unwrap_err(), SECRET_ERROR);

    let past_read_cap = OwnedFile::write(&letters(257));
    assert_eq!(secret(past_read_cap.path()).unwrap_err(), SIZE_ERROR);

    let mut spaced = letters(31);
    spaced.push(b' ');
    let spaced_file = OwnedFile::write(&spaced);
    assert_eq!(secret(spaced_file.path()).unwrap_err(), SECRET_ERROR);

    let mut del = letters(31);
    del.push(0x7f);
    let del_file = OwnedFile::write(&del);
    assert_eq!(secret(del_file.path()).unwrap_err(), SECRET_ERROR);

    let mut marks = vec![0x21; 16];
    marks.extend_from_slice(&[0x7e; 16]);
    let marks_file = OwnedFile::write(&marks);
    assert_eq!(secret(marks_file.path()).unwrap(), marks);
    assert_unchanged(&marks_file, 32);

    let mut doubled = letters(32);
    doubled.extend_from_slice(b"\n\n");
    let doubled_file = OwnedFile::write(&doubled);
    assert_eq!(secret(doubled_file.path()).unwrap_err(), SECRET_ERROR);

    let empty = OwnedFile::write(b"");
    assert_eq!(secret(empty.path()).unwrap_err(), SIZE_ERROR);
}

#[test]
fn config_port_accepts_bounds_and_rejects_invalid() {
    let present = serde_json::json!({
        "api_port": 18085,
        "preview_port": 65535,
        "low": 1024,
        "below": 1023,
        "above": 65536,
        "negative": -1,
        "text": "18085",
        "fraction": 18085.5,
        "empty": null
    });
    let before = present.clone();
    assert_eq!(config_port(&present, "api_port", 80).unwrap(), 18085);
    assert_eq!(config_port(&present, "preview_port", 80).unwrap(), 65535);
    assert_eq!(config_port(&present, "low", 80).unwrap(), 1024);
    assert_eq!(
        config_port(&present, "below", 18085).unwrap_err(),
        PORT_ERROR
    );
    assert_eq!(
        config_port(&present, "above", 18085).unwrap_err(),
        PORT_ERROR
    );
    assert_eq!(
        config_port(&present, "negative", 18085).unwrap_err(),
        PORT_ERROR
    );
    assert_eq!(
        config_port(&present, "text", 18085).unwrap_err(),
        PORT_ERROR
    );
    assert_eq!(
        config_port(&present, "fraction", 18085).unwrap_err(),
        PORT_ERROR
    );
    assert_eq!(
        config_port(&present, "empty", 18085).unwrap_err(),
        PORT_ERROR
    );
    assert_eq!(present, before);

    let absent = serde_json::json!({});
    assert_eq!(config_port(&absent, "api_port", 18085).unwrap(), 18085);
    assert_eq!(config_port(&absent, "preview_port", 18086).unwrap(), 18086);
    assert_eq!(config_port(&absent, "api_port", 1024).unwrap(), 1024);
    assert_eq!(config_port(&absent, "api_port", 65535).unwrap(), 65535);
    assert_eq!(
        config_port(&absent, "api_port", 1023).unwrap_err(),
        PORT_ERROR
    );
    assert_eq!(
        config_port(&absent, "api_port", 65536).unwrap_err(),
        PORT_ERROR
    );
    assert_eq!(absent, serde_json::json!({}));
}

#[test]
fn config_path_reads_strings_and_reports_missing() {
    let config = serde_json::json!({
        "artifact_directory": "/var/lib/forge-studio/artifacts",
        "api_token_file": "token",
        "count": 1
    });
    let before = config.clone();
    assert_eq!(
        config_path(&config, "artifact_directory").unwrap(),
        PathBuf::from("/var/lib/forge-studio/artifacts")
    );
    assert_eq!(
        config_path_value(&config, "api_token_file").unwrap(),
        config_path(&config, "api_token_file").unwrap()
    );
    assert_eq!(config_path(&config, "count").unwrap_err(), "missing count");
    assert_eq!(
        config_path_value(&config, "preview_key_file").unwrap_err(),
        "missing preview_key_file"
    );
    assert_eq!(config, before);
}

#[test]
fn validate_preview_origin_accepts_https_and_rejects_others() {
    for accepted in [
        "https://game-preview.example",
        "https://game-preview.example:443",
        "https://127.0.0.1:8443",
        "https://[::1]:8443",
    ] {
        validate_preview_origin(accepted).unwrap();
    }
    for rejected in [
        "http://game-preview.example",
        "HTTPS://game-preview.example",
        "https://game preview.example",
        "https://",
        "https://game-preview.example/play",
        "https://game-preview.example?x",
        "https://game-preview.example#x",
        "https://user@game-preview.example",
        "https://:443",
        "",
    ] {
        assert_eq!(
            validate_preview_origin(rejected).unwrap_err(),
            ORIGIN_ERROR,
            "{rejected}"
        );
    }
}

#[test]
fn public_controls_remain_unchanged() {
    assert_eq!(
        ACCEPTED_HEADERS,
        [
            "forge-envelope-version",
            "forge-contract-version",
            "forge-destination",
            "forge-request-id",
        ]
    );
    assert_eq!(forge_studio::service::PROFILE, "static-web");
    assert_eq!(forge_studio::artifact::LINK_SECONDS, 900);
    assert_eq!(
        forge_studio::artifact::CSP,
        concat!(
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; ",
            "img-src 'self' data:; media-src 'self'; font-src 'self'; connect-src 'self'; ",
            "worker-src 'self'; base-uri 'none'; frame-ancestors 'none'; object-src 'none'; ",
            "form-action 'none'"
        )
    );

    let controls = serde_json::json!({
        "preview_origin": "https://game-preview.example",
        "artifact_directory": "/var/lib/forge-studio/artifacts",
        "projects": []
    });
    let before = controls.clone();
    assert_eq!(config_port(&controls, "api_port", 18085).unwrap(), 18085);
    assert_eq!(
        config_port(&controls, "preview_port", 18086).unwrap(),
        18086
    );
    validate_preview_origin(controls["preview_origin"].as_str().unwrap()).unwrap();
    assert_eq!(
        config_path(&controls, "artifact_directory").unwrap(),
        PathBuf::from("/var/lib/forge-studio/artifacts")
    );
    assert_eq!(controls, before);
}
