use forge_ide::model::{Entry, FileContent, Name, ProjectReport, TreeNode};
use forge_ide::syntax::{
    Counts, Declaration, DeclarationKind, Implementation, Position, RustSummary, SourceSpan,
    SyntaxError,
};
use forge_ide_web_host::{load_config, project_report, HostConfig, StudioConfig};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-web-host-test-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn bin_cmd(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null());
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

fn span() -> SourceSpan {
    SourceSpan {
        start: Position { line: 1, column: 0 },
        end: Position { line: 2, column: 1 },
    }
}

fn decl(kind: DeclarationKind, name: &str, children: Vec<Declaration>) -> Declaration {
    Declaration {
        kind,
        name: name.into(),
        span: span(),
        children,
        module_inline: matches!(kind, DeclarationKind::Module).then_some(true),
        implementation: matches!(kind, DeclarationKind::Impl).then(|| Implementation {
            target: "Thing".into(),
            trait_path: Some("Display".into()),
            negative: false,
            is_unsafe: false,
        }),
    }
}

#[test]
fn project_report_covers_all_entry_content_name_and_declaration_variants() {
    let all_decls = vec![decl(
        DeclarationKind::Module,
        "m",
        vec![
            decl(DeclarationKind::Function, "f", vec![]),
            decl(
                DeclarationKind::Trait,
                "T",
                vec![
                    decl(DeclarationKind::TraitMethod, "tm", vec![]),
                    decl(DeclarationKind::AssociatedType, "Item", vec![]),
                ],
            ),
            decl(
                DeclarationKind::Impl,
                "impl Display for Thing",
                vec![decl(DeclarationKind::ImplMethod, "fmt", vec![])],
            ),
            decl(
                DeclarationKind::Struct,
                "S",
                vec![decl(DeclarationKind::Field, "x", vec![])],
            ),
            decl(
                DeclarationKind::Enum,
                "E",
                vec![decl(DeclarationKind::Variant, "A", vec![])],
            ),
            decl(DeclarationKind::Union, "U", vec![]),
            decl(DeclarationKind::TypeAlias, "Ty", vec![]),
            decl(DeclarationKind::Constant, "C", vec![]),
            decl(DeclarationKind::Static, "ST", vec![]),
            decl(DeclarationKind::Macro, "mac", vec![]),
        ],
    )];

    let report = ProjectReport {
        format_version: 1,
        complete: false,
        entries: 10,
        files: 5,
        bytes_read: 512,
        tree: TreeNode {
            name: Name::Utf8(".".into()),
            detail: Entry::Directory {
                children: vec![
                    TreeNode {
                        name: Name::Utf8("lib.rs".into()),
                        detail: Entry::File {
                            size_bytes: 100,
                            content: FileContent::Text {
                                sha256: [0xaa; 32],
                                lines: 10,
                                rust: Some(RustSummary {
                                    declarations: all_decls,
                                    counts: Counts {
                                        total: 16,
                                        modules: 1,
                                        free_functions: 1,
                                        traits: 1,
                                        impl_blocks: 1,
                                        trait_impls: 1,
                                        inherent_impls: 0,
                                        trait_methods: 1,
                                        impl_methods: 1,
                                        structs: 1,
                                        enums: 1,
                                        unions: 1,
                                        type_aliases: 1,
                                        associated_types: 1,
                                        constants: 1,
                                        statics: 1,
                                        macros: 1,
                                        variants: 1,
                                        fields: 1,
                                    },
                                }),
                            },
                        },
                    },
                    TreeNode {
                        name: Name::UnixBytes(vec![0xff, b'.', b'r', b's']),
                        detail: Entry::File {
                            size_bytes: 20,
                            content: FileContent::RustUnavailable {
                                sha256: [0xbb; 32],
                                lines: 1,
                                error: SyntaxError::Parse {
                                    message: "bad token".into(),
                                    span: span(),
                                },
                            },
                        },
                    },
                    TreeNode {
                        name: Name::WindowsWide(vec![0xD800, 0x0061]),
                        detail: Entry::File {
                            size_bytes: 4,
                            content: FileContent::Binary,
                        },
                    },
                    TreeNode {
                        name: Name::EncodedBytes(vec![1, 2, 3]),
                        detail: Entry::File {
                            size_bytes: 0,
                            content: FileContent::Unreadable {
                                message: "eacces".into(),
                            },
                        },
                    },
                    TreeNode {
                        name: Name::Utf8("huge.rs".into()),
                        detail: Entry::File {
                            size_bytes: 9_999_999,
                            content: FileContent::TooLarge,
                        },
                    },
                    TreeNode {
                        name: Name::Utf8("link".into()),
                        detail: Entry::Symlink,
                    },
                    TreeNode {
                        name: Name::Utf8("sock".into()),
                        detail: Entry::Other,
                    },
                    TreeNode {
                        name: Name::Utf8("target".into()),
                        detail: Entry::Excluded,
                    },
                    TreeNode {
                        name: Name::Utf8("secret".into()),
                        detail: Entry::Unreadable {
                            message: "perm".into(),
                        },
                    },
                ],
            },
        },
    };

    let view = project_report(report).unwrap();
    assert_eq!(view.entries.len(), 10);
    assert!(!view.complete);
    assert!(view.entries[1].declarations.len() >= 10);
}

#[test]
fn cli_and_config_validation_cover_error_paths() {
    let help = bin_cmd(env!("CARGO_BIN_EXE_forge-ide-web-host"))
        .args(["--help"])
        .output()
        .unwrap();
    assert!(help.status.success());

    let bad_args = bin_cmd(env!("CARGO_BIN_EXE_forge-ide-web-host"))
        .args(["serve", "--wrong"])
        .output()
        .unwrap();
    assert!(!bad_args.status.success());

    let dir = TempDir::new().unwrap();
    let bad_cfg = dir.path().join("bad.yaml");
    fs::write(&bad_cfg, "not: valid: config\n").unwrap();
    assert!(load_config(&bad_cfg).is_err());

    let studio_ok = StudioConfig {
        endpoint: "127.0.0.1:9000".parse::<SocketAddr>().unwrap(),
        token_file: PathBuf::from("/tmp/token"),
        preview_origin: "https://preview.example.test".into(),
    };
    let host_bad = HostConfig {
        access: None,
        bind: "0.0.0.0:9001".parse::<SocketAddr>().unwrap(),
        public_origin: Some("http://insecure.example.test".into()),
        session_auth: forge_ide_web_host::SessionAuth::Pairing,
        assets: dir.path().to_path_buf(),
        alternate_cooked_assets: None,
        cooked_replay_archive: None,
        chat: None,
        studio: Some(studio_ok),
        work: None,
        usage: None,
        nodes: vec![],
        limits: Default::default(),
    };
    assert!(host_bad.validate().is_err());
}
