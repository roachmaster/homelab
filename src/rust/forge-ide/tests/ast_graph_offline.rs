use forge_ide::ast_graph::{
    analyze_file, AstFileStatus, AstGraphLimits, AstGraphRequest, AstGraphTask, AstVisibility,
};
use forge_ide::syntax::{DeclarationKind, SyntaxError};
use std::collections::BTreeMap;

#[test]
fn analyze_file_extracts_every_rust_item_kind_refs_and_attrs() {
    let sample = r#"
#[cfg(feature = "alpha")]
pub use crate::alpha::{One, Two as AliasTwo, *};
extern crate core as core_alias;

#[path = "sub/external.rs"]
pub(crate) mod external_mod;

#[cfg_attr(target_os = "linux", path = "linux.rs")]
pub mod inline_mod {
    include!("inc.rs");
    pub fn nested_fn(x: crate::alpha::One) -> usize {
        helper_call(x)
    }
}

pub trait Runner<T> {
    type Output;
    const LIMIT: usize = 8;
    fn run(&self, item: T) -> Self::Output;
}

pub struct Record {
    pub(super) id: u64,
    tags: Vec<String>,
}

pub struct TuplePair(pub i32, u32);
pub struct UnitMarker;

pub enum Mode {
    Fast,
    Sized(u32),
    Named { code: i32 },
}

pub union RawBits {
    pub as_u32: u32,
    as_f32: f32,
}

impl<T> Runner<T> for Record {
    type Output = usize;
    fn run(&self, _item: T) -> usize {
        self.id as usize
    }
}

impl Record {
    pub fn count(&self) -> usize {
        self.tags.len()
    }
}

pub extern "C" fn exported_abi(arg: i32) -> i32 {
    arg + 1
}

pub type AliasMap = BTreeMap<String, Mode>;
pub const DEFAULT_CAP: usize = 16;
static GLOBAL_COUNT: usize = 0;

macro_rules! mk_item {
    ($name:ident) => {
        pub fn $name() {}
    };
}

mk_item!(generated_one);
"#;

    let limits = AstGraphLimits::default();
    let syntax = analyze_file(sample, &limits).expect("valid AST syntax");
    assert!(!syntax.imports_truncated);
    assert!(!syntax.references_truncated);
    assert!(syntax.has_item_macros);
    assert!(syntax.includes.contains(&"inc.rs".to_string()));
    assert!(syntax.imports.len() >= 4);
    assert!(syntax
        .imports
        .iter()
        .any(|i| i.extern_crate && i.alias.as_deref() == Some("core_alias")));
    assert!(syntax
        .modules
        .iter()
        .any(|m| m.name == "external_mod" && !m.inline));
    assert!(syntax
        .modules
        .iter()
        .any(|m| m.name == "inline_mod" && m.inline));

    let kinds: Vec<DeclarationKind> = syntax.declarations.iter().map(|d| d.kind).collect();
    assert!(kinds.contains(&DeclarationKind::Trait));
    assert!(kinds.contains(&DeclarationKind::Struct));
    assert!(kinds.contains(&DeclarationKind::Enum));
    assert!(kinds.contains(&DeclarationKind::Union));
    assert!(kinds.contains(&DeclarationKind::Impl));
    assert!(kinds.contains(&DeclarationKind::Function));
    assert!(kinds.contains(&DeclarationKind::TypeAlias));
    assert!(kinds.contains(&DeclarationKind::Constant));
    assert!(kinds.contains(&DeclarationKind::Static));
    assert!(kinds.contains(&DeclarationKind::Macro));

    let abi_fn = syntax
        .declarations
        .iter()
        .find(|d| d.name == "exported_abi")
        .unwrap();
    assert!(matches!(abi_fn.visibility, AstVisibility::Pub));
    assert!(abi_fn.attrs.exported);
}

#[test]
fn analyze_file_enforces_limits_truncations_and_parse_errors() {
    let mut bad_limits = AstGraphLimits::default();
    bad_limits.max_declarations_per_file = 0;
    assert!(matches!(
        analyze_file("struct A;", &bad_limits),
        Err(SyntaxError::InvalidLimits { .. })
    ));

    assert!(matches!(
        analyze_file("fn broken(", &AstGraphLimits::default()),
        Err(SyntaxError::Parse { .. })
    ));

    let tight_imports = AstGraphLimits {
        max_imports_per_file: 1,
        max_references_per_decl: 1,
        max_references_per_file: 1,
        ..AstGraphLimits::default()
    };
    let syntax = analyze_file(
        "use a::B; extern crate foo; fn f(x: u32, y: i64, z: String) { let _ = (x, y, z); }",
        &tight_imports,
    )
    .unwrap();
    assert!(syntax.imports_truncated);
    assert!(syntax.references_truncated);

    let tight_decls = AstGraphLimits {
        max_declarations_per_file: 1,
        ..AstGraphLimits::default()
    };
    assert!(analyze_file("struct A; struct B;", &tight_decls).is_err());

    let _ = (
        AstGraphRequest::Workspace,
        AstFileStatus::Binary,
        BTreeMap::<String, usize>::new(),
    );
    let _ = AstGraphLimits {
        max_entries: 0,
        ..AstGraphLimits::default()
    }
    .validate()
    .unwrap_err();
    let _ = AstGraphTask::new((), AstGraphLimits::default(), vec!["".into()]).err();
}
