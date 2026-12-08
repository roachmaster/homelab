//! Explicit build-boundary I/O for the Portal IDE asset bundle; no runtime
//! host or application domain decisions.
use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_portal_web::generate::{
    application::{ide_document, ide_transport, IDE_THEME},
    register_assets, AssetConfig,
};
use std::{
    error::Error,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

pub fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    const USAGE: &str = "forge-portal-assets --wasm BUILT_APP.wasm --output NEW_DIRECTORY [--playtest-wasm TITLE.wasm] [--studio-wasm STUDIO.wasm]";
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!(
            "{USAGE}\nCreates deterministic Portal assets; refuses an existing output directory."
        );
        return Ok(());
    }
    if args.len() < 4 || args[0] != "--wasm" || args[2] != "--output" || args.len() % 2 != 0 {
        return Err(USAGE.into());
    }
    let mut playtest = None;
    let mut studio = None;
    for pair in args[4..].chunks_exact(2) {
        match pair[0].to_str() {
            Some("--playtest-wasm") if playtest.is_none() => playtest = Some(Path::new(&pair[1])),
            Some("--studio-wasm") if studio.is_none() => studio = Some(Path::new(&pair[1])),
            _ => return Err(USAGE.into()),
        }
    }
    let mut wasm = Vec::new();
    File::open(&args[1])?
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut wasm)?;
    let group = register_assets(
        "portal.assets",
        AssetConfig {
            document: ide_document(),
            theme_yaml: IDE_THEME.into(),
            transport: ide_transport(),
            wasm,
        },
    )?;
    let frozen = Registry::new().register(group)?.freeze()?;
    let ((), factory) = frozen.into_factories();
    let provider = Singleton::new(factory.create()?);
    let assets = provider.acquire()?;
    let output = PathBuf::from(&args[3]);
    fs::create_dir(&output)?;
    let result = (|| -> Result<(), std::io::Error> {
        for (path, bytes) in &assets.files {
            fs::write(output.join(path), bytes)?;
        }
        fs::write(output.join("manifest.json"), &assets.manifest)?;
        if let Some(path) = playtest {
            write_wasm(&output, "scout-playtest.wasm", path)?;
        }
        if let Some(path) = studio {
            write_wasm(&output, "studio.wasm", path)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&output);
    }
    result?;
    println!(
        "Generated {} Portal assets at {}",
        assets.files.len(),
        output.display()
    );
    Ok(())
}

fn write_wasm(output: &Path, name: &str, path: &Path) -> std::io::Result<()> {
    use sha2::{Digest, Sha256};
    const LIMIT: usize = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if !bytes.starts_with(b"\0asm\x01\0\0\0")
        || bytes.len() > LIMIT
        || (name == "studio.wasm" && bytes.len() == 8)
    {
        return Err(std::io::Error::other(format!("invalid module for {name}")));
    }
    fs::write(
        output.join(format!("{name}.sha256")),
        format!("{:x}", Sha256::digest(&bytes)),
    )?;
    fs::write(output.join(name), &bytes)
}
