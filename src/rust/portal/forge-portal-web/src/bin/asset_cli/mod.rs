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
    path::PathBuf,
};

pub fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{} --wasm BUILT_APP.wasm --output NEW_DIRECTORY [--playtest-wasm TITLE.wasm]\nCreates deterministic Portal assets; refuses an existing output directory.", env!("CARGO_BIN_NAME"));
        return Ok(());
    }
    if !matches!(args.len(), 4 | 6)
        || args[0] != "--wasm"
        || args[2] != "--output"
        || (args.len() == 6 && args[4] != "--playtest-wasm")
    {
        return Err("usage: forge-portal-assets --wasm BUILT_APP.wasm --output NEW_DIRECTORY [--playtest-wasm TITLE.wasm]".into());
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
        if let Some(path) = args.get(5) {
            use sha2::{Digest, Sha256};
            let mut game = Vec::new();
            File::open(path)?
                .take(8 * 1024 * 1024 + 1)
                .read_to_end(&mut game)?;
            if !game.starts_with(b"\0asm\x01\0\0\0") || game.len() > 8 * 1024 * 1024 {
                return Err(std::io::Error::other("invalid playtest WASM"));
            }
            fs::write(
                output.join("scout-playtest.wasm.sha256"),
                format!("{:x}", Sha256::digest(&game)),
            )?;
            fs::write(output.join("scout-playtest.wasm"), &game)?;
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
