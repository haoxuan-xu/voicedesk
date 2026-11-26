//! Cloud streaming speech recognition over protocol-defined WebSocket backends.

mod config;
mod engine;
pub mod model_facts;
mod pcm;
mod protocol;
mod query_stream;
mod session;
mod session_worker;
mod task_duplex;
mod task_duplex_wire;
mod token_stream;
mod transport;

pub use config::{BUNDLED_CONFIG, CloudAsrConfig};
pub use engine::CloudAsrEngine;
pub use model_facts::{
    AudioEncoding, CloudModelSpec, LanguageCodes, ProtocolKind, capabilities_of, parse_model_spec,
    provider_capabilities_of, validate_provider,
};
