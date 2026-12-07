//! Exercises the Studio archive and publication contract with owned fixture files.

use super::super::build::build_from_archive;
use super::super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const PREVIEW: &str = "preview";
const INDEX: &[u8] = b"<h1>preview</h1>";
const SCRIPT: &[u8] = b"void 0";
const STYLE: &[u8] = b"body{}";
const LONG_SCRIPT: &[u8] = b"use strict";
const JSON_BODY: &[u8] = br#"{"ok":true}"#;
const TEXT: &[u8] = b"hello";
const MODULE: &[u8] = b"export{}";
const WASM: &[u8] = b"\0asm";
const BIN: &[u8] = &[1, 2, 3, 4];
const PNG: &[u8] = &[0x89, b'P', b'N', b'G'];
const WEBP: &[u8] = b"RIFF";
const JPG: &[u8] = b"jpg";
const JPEG: &[u8] = b"jpeg";
const GIF: &[u8] = b"GIF89a";
const ICO: &[u8] = b"icon";
const SVG: &[u8] = b"<svg/>";
const OGG: &[u8] = b"OggS";
const WAV: &[u8] = b"RIFF";
const WOFF: &[u8] = b"wOF2";
const EXACT_BODY: &[u8] = b"full";
const HTML_TYPE: &str = "text/html; charset=utf-8";
const JS_TYPE: &str = "text/javascript; charset=utf-8";
const CSS_TYPE: &str = "text/css; charset=utf-8";
const JSON_TYPE: &str = "application/json";
const TEXT_TYPE: &str = "text/plain; charset=utf-8";
const UNSUPPORTED: &str = "unsupported preview entry";
const MISSING_INDEX: &str = "preview index missing or artifact exceeds limit";
const INCOMPLETE: &str = "incomplete git archive";

struct Piece {
    path: &'static str,
    kind: &'static str,
    body: &'static [u8],
}

const PIECES: &[Piece] = &[
    Piece {
        path: "note.txt",
        kind: TEXT_TYPE,
        body: TEXT,
    },
    Piece {
        path: "mod.mjs",
        kind: JS_TYPE,
        body: MODULE,
    },
    Piece {
        path: "core.wasm",
        kind: "application/wasm",
        body: WASM,
    },
    Piece {
        path: "blob.bin",
        kind: "application/octet-stream",
        body: BIN,
    },
    Piece {
        path: "icon.png",
        kind: "image/png",
        body: PNG,
    },
    Piece {
        path: "face.webp",
        kind: "image/webp",
        body: WEBP,
    },
    Piece {
        path: "photo.jpg",
        kind: "image/jpeg",
        body: JPG,
    },
    Piece {
        path: "photo.jpeg",
        kind: "image/jpeg",
        body: JPEG,
    },
    Piece {
        path: "anim.gif",
        kind: "image/gif",
        body: GIF,
    },
    Piece {
        path: "tab.ico",
        kind: "image/x-icon",
        body: ICO,
    },
    Piece {
        path: "mark.svg",
        kind: "image/svg+xml",
        body: SVG,
    },
    Piece {
        path: "tone.ogg",
        kind: "audio/ogg",
        body: OGG,
    },
    Piece {
        path: "assets/wave.wav",
        kind: "audio/wav",
        body: WAV,
    },
    Piece {
        path: "font.woff2",
        kind: "font/woff2",
        body: WOFF,
    },
];

struct PrivateFixture {
    path: PathBuf,
}

impl PrivateFixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "forge-studio-artifact-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&path).unwrap_or_else(|error| panic!("create {}: {error}", path.display()));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        Self { path }
    }

    fn entries(&self) -> Vec<String> {
        let mut names = fs::read_dir(&self.path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        names
    }
}

impl Drop for PrivateFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct TarBuilder {
    bytes: Vec<u8>,
}

impl TarBuilder {
    fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    fn header(name: &str, size: usize, typeflag: u8) -> [u8; 512] {
        assert!(name.len() <= 100, "tar name {name} exceeds 100 bytes");
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let size_field = format!("{size:011o}");
        header[124..135].copy_from_slice(size_field.as_bytes());
        header[156] = typeflag;
        header
    }

    fn push(&mut self, header: &[u8; 512], data: &[u8]) -> &mut Self {
        self.bytes.extend_from_slice(header);
        self.bytes.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        self.bytes.extend(std::iter::repeat_n(0, pad));
        self
    }

    fn raw(&mut self, name: &str, typeflag: u8, data: &[u8], prefix: Option<&str>) -> &mut Self {
        let mut header = Self::header(name, data.len(), typeflag);
        if let Some(prefix) = prefix {
            assert!(prefix.len() <= 155, "ustar prefix exceeds 155 bytes");
            header[257..262].copy_from_slice(b"ustar");
            header[263..265].copy_from_slice(b"00");
            header[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        }
        self.push(&header, data)
    }

    fn file(&mut self, name: &str, data: &[u8]) -> &mut Self {
        self.raw(name, b'0', data, None)
    }

    fn old_file(&mut self, name: &str, data: &[u8]) -> &mut Self {
        self.raw(name, 0, data, None)
    }

    fn directory(&mut self, name: &str) -> &mut Self {
        self.raw(name, b'5', b"", None)
    }

    fn ustar_file(&mut self, prefix: &str, name: &str, data: &[u8]) -> &mut Self {
        self.raw(name, b'0', data, Some(prefix))
    }

    fn pax(&mut self, typeflag: u8, body: &str) -> &mut Self {
        self.raw("./PaxHeaders/entry", typeflag, &pax_record(body), None)
    }

    fn gnu_name(&mut self, path: &str) -> &mut Self {
        let mut data = path.as_bytes().to_vec();
        data.push(0);
        data.extend_from_slice(b"ignored-tail");
        self.raw("././@LongLink", b'L', &data, None)
    }

    fn filled_prefix(&mut self, name: &str, data: &[u8], prefix: &[u8; 155]) -> &mut Self {
        let mut header = Self::header(name, data.len(), b'0');
        header[257..262].copy_from_slice(b"ustar");
        header[263..265].copy_from_slice(b"00");
        header[345..500].copy_from_slice(prefix);
        self.push(&header, data)
    }

    fn claim_truncated(&mut self, name: &str, claimed: usize) -> &mut Self {
        let header = Self::header(name, claimed, b'0');
        self.bytes.extend_from_slice(&header);
        self.bytes.extend_from_slice(b"short");
        self
    }

    fn archive(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    fn finish(&self) -> Vec<u8> {
        let mut bytes = self.bytes.clone();
        bytes.extend_from_slice(&[0u8; 1024]);
        bytes
    }
}

fn pax_record(body: &str) -> Vec<u8> {
    let suffix = format!(" {body}\n");
    let mut digits = 1usize;
    let total = loop {
        let total = digits + suffix.len();
        let width = total.to_string().len();
        if width == digits {
            break total;
        }
        digits = width;
    };
    let record = format!("{total}{suffix}").into_bytes();
    assert_eq!(record.len(), total);
    record
}

fn long_script_path() -> String {
    let file = format!("{}.js", "b".repeat(40));
    format!(
        "preview/vendor/{file_parent}/{file}",
        file_parent = "a".repeat(64)
    )
}

fn exact_name_entry() -> String {
    let file = format!("{}.txt", "b".repeat(23));
    format!("preview/{parent}/{file}", parent = "a".repeat(64))
}

fn valid_preview() -> TarBuilder {
    let mut tar = TarBuilder::new();
    tar.directory("preview");
    tar.directory("preview/assets");
    tar.directory("outside");
    tar.pax(b'g', "comment=studio");
    tar.raw(
        "./PaxHeaders/zero",
        b'x',
        b"0 path=preview/stolen.html\n",
        None,
    );
    tar.raw(
        "./PaxHeaders/huge",
        b'x',
        b"99 path=preview/stolen.html\n",
        None,
    );
    tar.raw("./PaxHeaders/bad", b'x', b"not a record", None);
    tar.raw("preview/index.html", b'0', INDEX, Some(""));
    tar.pax(b'x', "path=preview/app.js");
    tar.file("short.js", SCRIPT);
    tar.ustar_file("preview", "style.css", STYLE);
    tar.gnu_name(&long_script_path());
    tar.file("short.bin", LONG_SCRIPT);
    tar.old_file("preview/meta.json", JSON_BODY);
    tar.file(&exact_name_entry(), EXACT_BODY);
    for piece in PIECES {
        tar.file(&format!("preview/{}", piece.path), piece.body);
    }
    tar
}

fn named(name: &str, body: &[u8]) -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.file(name, body);
    tar.finish()
}

fn ordered(first: &str, first_body: &[u8], second: &str, second_body: &[u8]) -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.file(first, first_body);
    tar.file(second, second_body);
    tar.finish()
}

fn index_archive() -> Vec<u8> {
    named("preview/index.html", INDEX)
}

fn component_archive() -> Vec<u8> {
    named(&format!("preview/{}.txt", "c".repeat(65)), b"x")
}

fn overlong_archive() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.gnu_name(&format!("preview/{}", "d".repeat(241)));
    tar.file("short.txt", b"x");
    tar.finish()
}

fn duplicate_index() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.ustar_file("preview", "index.html", INDEX);
    tar.file("preview/index.html", INDEX);
    tar.finish()
}

fn symlink_index() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.raw("preview/index.html", b'2', b"", None);
    tar.finish()
}

fn directory_index() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.directory("preview/index.html");
    tar.finish()
}

fn gnu_parent_archive() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.gnu_name("preview/../index.html");
    tar.file("short.html", INDEX);
    tar.finish()
}

fn pax_outside_archive() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.pax(b'x', "path=other/index.html");
    tar.file("short.html", INDEX);
    tar.finish()
}

fn filled_prefix_archive() -> Vec<u8> {
    let mut prefix = [b'p'; 155];
    prefix[..8].copy_from_slice(b"preview/");
    assert!(prefix.iter().all(|byte| *byte != 0));
    let mut tar = TarBuilder::new();
    tar.filled_prefix("index.html", INDEX, &prefix);
    tar.finish()
}

fn truncated_archive() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.claim_truncated("preview/index.html", 4096);
    tar.archive()
}

fn truncated_after_index() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.file("preview/index.html", INDEX);
    tar.claim_truncated("preview/note.txt", 4096);
    tar.archive()
}

fn over_entry_ceiling() -> Vec<u8> {
    let mut tar = TarBuilder::new();
    tar.file("preview/index.html", INDEX);
    for index in 0..MAX_ENTRIES {
        tar.file(&format!("preview/n{index}.txt"), b"x");
    }
    tar.finish()
}

fn store_preview(directory: &Path, archive: &[u8]) -> Result<(String, i64), String> {
    let content = build_from_archive(archive, PREVIEW)?;
    publish(directory, &content)
}

fn expect_rejected(fixture: &PrivateFixture, archive: &[u8], message: &str) {
    assert_eq!(store_preview(&fixture.path, archive).unwrap_err(), message);
    assert!(
        fixture.entries().is_empty(),
        "rejected preview left an artifact"
    );
}

fn assert_no_temporary(fixture: &PrivateFixture) {
    let temporary: Vec<_> = fixture
        .entries()
        .into_iter()
        .filter(|name| name.starts_with('.') || name.ends_with(".tmp"))
        .collect();
    assert!(
        temporary.is_empty(),
        "temporary artifacts left: {temporary:?}"
    );
}

fn assert_asset(content: &[u8], path: &str, kind: &str, body: &[u8]) {
    let (served_kind, served_body) =
        asset(content, path).unwrap_or_else(|| panic!("missing {path}"));
    assert_eq!(served_kind, kind, "{path}");
    assert_eq!(served_body, body, "{path}");
}

fn assert_preview_assets(content: &[u8]) {
    assert_asset(content, "index.html", HTML_TYPE, INDEX);
    assert_asset(content, "app.js", JS_TYPE, SCRIPT);
    assert_asset(content, "style.css", CSS_TYPE, STYLE);
    assert_asset(content, "meta.json", JSON_TYPE, JSON_BODY);
    let long_relative = long_script_path()
        .strip_prefix("preview/")
        .unwrap()
        .to_string();
    assert_asset(content, &long_relative, JS_TYPE, LONG_SCRIPT);
    let exact_relative = exact_name_entry()
        .strip_prefix("preview/")
        .unwrap()
        .to_string();
    assert_asset(content, &exact_relative, TEXT_TYPE, EXACT_BODY);
    for piece in PIECES {
        assert_asset(content, piece.path, piece.kind, piece.body);
    }
    for absent in [
        "short.js",
        "short.bin",
        "stolen.html",
        "run.exe",
        "preview/index.html",
        "../index.html",
        ".secret.txt",
        "",
        "missing.txt",
        "outside",
    ] {
        assert!(asset(content, absent).is_none(), "{absent}");
    }
}

#[test]
fn preview_archive_is_deterministic_and_serves_named_assets() {
    let long_path = long_script_path();
    let exact_name = exact_name_entry();
    assert!(long_path.len() > 100);
    assert!(long_path.strip_prefix("preview/").unwrap().len() <= 240);
    assert_eq!(exact_name.len(), 100);
    assert!(path_ok(long_path.strip_prefix("preview/").unwrap()));
    assert!(path_ok(exact_name.strip_prefix("preview/").unwrap()));

    let open = valid_preview().archive();
    let closed = valid_preview().finish();
    assert!(closed.len() < 64 * 1024);
    let first = build_from_archive(&closed, PREVIEW).unwrap();
    let second = build_from_archive(&closed, PREVIEW).unwrap();
    let from_open = build_from_archive(&open, PREVIEW).unwrap();
    assert_eq!(first, second);
    assert_eq!(first, from_open);
    assert!(first.starts_with(b"PK\x03\x04"));
    assert!(first.len() <= MAX_ARTIFACT);

    let mut hostile = closed;
    let mut extra = TarBuilder::new();
    extra.file("preview/run.exe", b"MZ");
    hostile.extend_from_slice(&extra.archive());
    let with_hostile = build_from_archive(&hostile, PREVIEW).unwrap();
    assert_eq!(with_hostile, first);
    assert_preview_assets(&first);

    let forward = ordered("preview/index.html", INDEX, "preview/note.txt", TEXT);
    let reverse = ordered("preview/note.txt", TEXT, "preview/index.html", INDEX);
    let forward_zip = build_from_archive(&forward, PREVIEW).unwrap();
    let reverse_zip = build_from_archive(&reverse, PREVIEW).unwrap();
    assert_ne!(forward_zip, reverse_zip);
    assert_asset(&forward_zip, "index.html", HTML_TYPE, INDEX);
    assert_asset(&reverse_zip, "index.html", HTML_TYPE, INDEX);
    assert_asset(&forward_zip, "note.txt", TEXT_TYPE, TEXT);
    assert_asset(&reverse_zip, "note.txt", TEXT_TYPE, TEXT);
}

#[test]
fn empty_index_is_served_when_directories_are_skipped() {
    let mut tar = TarBuilder::new();
    tar.directory("preview");
    tar.directory("outside");
    tar.file("preview/index.html", b"");
    let archive = tar.finish();
    let first = build_from_archive(&archive, PREVIEW).unwrap();
    let second = build_from_archive(&archive, PREVIEW).unwrap();
    assert_eq!(first, second);
    assert_asset(&first, "index.html", HTML_TYPE, b"");
    assert!(asset(&first, "outside").is_none());
}

#[test]
fn publish_and_read_preserve_preview_bytes() {
    let archive = valid_preview().finish();
    let zip = build_from_archive(&archive, PREVIEW).unwrap();
    let again = build_from_archive(&archive, PREVIEW).unwrap();
    assert_eq!(zip, again);
    let fixture = PrivateFixture::new();
    let other = PrivateFixture::new();
    let (digest, length) = publish(&fixture.path, &zip).unwrap();
    assert_eq!(length, i64::try_from(zip.len()).unwrap());
    assert_eq!(digest, sha256_hex(&zip));
    assert_eq!(digest.len(), 64);
    let destination = fixture.path.join(format!("{digest}.zip"));
    let metadata = fs::symlink_metadata(&destination).unwrap();
    assert!(metadata.file_type().is_file());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o640);
    assert_eq!(fs::read(&destination).unwrap(), zip);
    let stored = read_artifact(&fixture.path, &digest).unwrap();
    assert_eq!(stored, zip);
    assert_eq!(sha256_hex(&stored), digest);
    assert_preview_assets(&stored);
    let republished = publish(&fixture.path, &zip).unwrap();
    assert_eq!(republished, (digest.clone(), length));
    assert_eq!(fs::read(&destination).unwrap(), zip);
    assert_eq!(fixture.entries(), vec![format!("{digest}.zip")]);
    assert_no_temporary(&fixture);
    let (other_digest, _) = publish(&other.path, &again).unwrap();
    assert_eq!(other_digest, digest);
    assert_eq!(read_artifact(&other.path, &other_digest).unwrap(), zip);
}

#[test]
fn rejected_entries_leave_the_fixture_empty() {
    let fixture = PrivateFixture::new();
    let cases: &[(&str, &[u8], &str)] = &[
        ("other/index.html", INDEX, UNSUPPORTED),
        ("preview/my file.html", INDEX, UNSUPPORTED),
        ("preview/../index.html", INDEX, UNSUPPORTED),
        ("preview/", INDEX, UNSUPPORTED),
        ("preview/.secret.txt", INDEX, UNSUPPORTED),
        ("preview/index.HTML", INDEX, UNSUPPORTED),
        ("preview/run.exe", b"MZ", UNSUPPORTED),
        ("preview/app.js", SCRIPT, MISSING_INDEX),
        ("preview/assets/index.html", INDEX, MISSING_INDEX),
    ];
    for (name, body, message) in cases {
        expect_rejected(&fixture, &named(name, body), message);
    }
    expect_rejected(&fixture, &component_archive(), UNSUPPORTED);
    expect_rejected(&fixture, &overlong_archive(), UNSUPPORTED);
    expect_rejected(&fixture, &duplicate_index(), UNSUPPORTED);
    expect_rejected(&fixture, &symlink_index(), UNSUPPORTED);
    expect_rejected(&fixture, &gnu_parent_archive(), UNSUPPORTED);
    expect_rejected(&fixture, &pax_outside_archive(), UNSUPPORTED);
    expect_rejected(&fixture, &filled_prefix_archive(), UNSUPPORTED);
    expect_rejected(&fixture, &directory_index(), MISSING_INDEX);
    expect_rejected(&fixture, &[0u8; 1024], MISSING_INDEX);
    expect_rejected(&fixture, &truncated_archive(), INCOMPLETE);
    expect_rejected(&fixture, &truncated_after_index(), INCOMPLETE);
    let ceiling = over_entry_ceiling();
    assert!(ceiling.len() < MAX_ARTIFACT);
    expect_rejected(&fixture, &ceiling, UNSUPPORTED);
}

#[test]
fn publish_withholds_unverified_targets_and_drops_temporaries() {
    let zip = build_from_archive(&index_archive(), PREVIEW).unwrap();
    let digest = sha256_hex(&zip);
    let fixture = PrivateFixture::new();
    assert!(read_artifact(&fixture.path, "").is_none());
    assert!(read_artifact(&fixture.path, &"ab".repeat(31)).is_none());
    assert!(read_artifact(&fixture.path, &"ab".repeat(32)).is_none());
    assert!(read_artifact(&fixture.path, &"a".repeat(63)).is_none());
    assert!(read_artifact(&fixture.path, &"a".repeat(65)).is_none());
    let mut upper = "ab".repeat(32);
    upper.replace_range(0..1, "A");
    assert_eq!(upper.len(), 64);
    assert!(read_artifact(&fixture.path, &upper).is_none());
    let mut non_hex = "a".repeat(64);
    non_hex.replace_range(10..11, "g");
    assert!(read_artifact(&fixture.path, &non_hex).is_none());
    assert!(read_artifact(&fixture.path, "../blocked").is_none());

    let missing = fixture.path.join("missing");
    assert_eq!(
        publish(&missing, &zip).unwrap_err(),
        "No such file or directory (os error 2)"
    );
    assert!(!missing.exists());

    let blocked = fixture.path.join("blocked");
    fs::write(&blocked, b"keep").unwrap();
    assert_eq!(
        publish(&blocked, &zip).unwrap_err(),
        "Not a directory (os error 20)"
    );
    assert_eq!(fs::read(&blocked).unwrap(), b"keep");

    let occupied = fixture.path.join(format!("{digest}.zip"));
    fs::write(&occupied, b"tampered-artifact").unwrap();
    assert_eq!(
        publish(&fixture.path, &zip).unwrap_err(),
        "stored artifact cannot be verified"
    );
    assert_eq!(fs::read(&occupied).unwrap(), b"tampered-artifact");
    assert!(read_artifact(&fixture.path, &digest).is_none());
    assert_no_temporary(&fixture);

    fs::remove_file(&occupied).unwrap();
    fs::create_dir(&occupied).unwrap();
    assert_eq!(
        publish(&fixture.path, &zip).unwrap_err(),
        "stored artifact cannot be verified"
    );
    assert!(occupied.is_dir());
    assert!(read_artifact(&fixture.path, &digest).is_none());
    assert_no_temporary(&fixture);

    fs::remove_dir(&occupied).unwrap();
    std::os::unix::fs::symlink("withheld-target", &occupied).unwrap();
    fs::write(fixture.path.join("withheld-target"), &zip).unwrap();
    assert_eq!(
        publish(&fixture.path, &zip).unwrap_err(),
        "stored artifact cannot be verified"
    );
    assert!(fs::symlink_metadata(&occupied)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(read_artifact(&fixture.path, &digest).is_none());
    assert_eq!(fs::read(fixture.path.join("withheld-target")).unwrap(), zip);
    assert_no_temporary(&fixture);
}
