//! Design-driven generation prototype (`assemble`, `generate`, `repair`)
//! wired over `forge-core` `IoClient` ports, `Factory` / `InstanceProvider`,
//! and effect-free `PreparedGroup` bootstrap registration.

pub mod assemble;
pub mod assembly;
pub mod boot;
pub mod model;
pub mod policy;
pub mod ports;

pub use assemble::{
    approx_tokens, build_packet, cargo_toml_content, find_invented_modules, find_loop_line,
    split_needs, strip_fences, ANSWER, CARGO_TOML_DEFAULT, SYSTEM_PROMPT,
};
#[cfg(feature = "http")]
pub use assembly::register_design_forge;
pub use assembly::{
    register_design_forge_with, DesignForgeConfig, DesignForgeFactories, DesignForgeServiceFactory,
    GenericDesignForgeFactories, DESIGN_FORGE_BINDING, DESIGN_FORGE_GROUP,
};
pub use model::{
    Card, ChatMessage, CrateSpec, DesignForgeError, DesignStore, GenerationItemReport,
    GenerationReport, HallucinationKind, LlmLogRecord, RepairReport,
};
pub use policy::DesignForgeService;
#[cfg(feature = "http")]
pub use ports::UreqLlmClient;
pub use ports::{
    FsError, FsRequest, FsResponse, LlmError, LlmRequest, LlmResponse, SystemFsClient,
};
