use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_doc_tools::design_forge::boot::memory::{MemoryFsClient, MemoryLlmClient};
use forge_doc_tools::design_forge::boot::{register_with, BootError, Config};
use forge_doc_tools::design_forge::{FsRequest, FsResponse, LlmRequest, LlmResponse};
use forge_scene::bdd::{ensure, verify, Steps};
use std::path::PathBuf;

const FEATURE: &str =
    include_str!("../../../../../forge-scene/features/forge_design_forge_boot.feature");

#[derive(Default)]
struct World {
    config_rejected: bool,
    card_ok: bool,
    reply_ok: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the design-forge boot module can validate configuration without network I/O",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the design-forge boot module can wire FS and LLM doubles",
            |_, _| Ok(()),
        )
        .when(
            "design-forge is staged with a non-HTTP endpoint URL",
            |w, _| {
                let bad = Config {
                    api_url: "ftp://example.invalid".into(),
                    ..Config::default()
                };
                w.config_rejected = matches!(
                    register_with(bad, MemoryFsClient::new(), MemoryLlmClient::default()),
                    Err(BootError::Configuration(_))
                );
                Ok(())
            },
        )
        .when(
            "design-forge is registered with memory doubles and reads a card and completion",
            |w, _| {
                let fs = MemoryFsClient::new();
                fs.seed("/design/intro.md", "hello card");
                let llm = MemoryLlmClient::returning("fn generated() {}");
                let frozen = Registry::new()
                    .register(register_with(Config::default(), fs, llm).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let fs_p = Singleton::new(f.fs.create().map_err(|e| e.to_string())?);
                let txt = fs_p
                    .acquire()
                    .unwrap()
                    .execute(FsRequest::ReadText(PathBuf::from("/design/intro.md")))
                    .map_err(|e| e.to_string())?;
                w.card_ok = txt == FsResponse::Text("hello card".into());

                let llm_p = Singleton::new(f.llm.create().map_err(|e| e.to_string())?);
                let comp = llm_p
                    .acquire()
                    .unwrap()
                    .execute(LlmRequest::ChatCompletion {
                        url: "http://127.0.0.1:8080/v1/chat/completions".into(),
                        model: "test".into(),
                        messages: vec![],
                        temperature: 0.0,
                        max_tokens: 64,
                        timeout_secs: 5,
                    })
                    .map_err(|e| e.to_string())?;
                w.reply_ok = matches!(
                    comp,
                    LlmResponse::Completion { content, .. } if content == "fn generated() {}"
                );
                Ok(())
            },
        )
        .then(
            "registration rejects the configuration before freeze",
            |w, _| ensure(w.config_rejected, "expected BootError::Configuration"),
        )
        .then("the card text and completion reply are returned", |w, _| {
            ensure(w.card_ok, "card text mismatch")?;
            ensure(w.reply_ok, "completion reply mismatch")
        })
}

#[test]
fn forge_design_forge_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_design_forge_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
