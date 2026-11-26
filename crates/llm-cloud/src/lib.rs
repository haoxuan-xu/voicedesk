//! Cloud language-model engine speaking a chat-completions HTTP interface.
//!
//! Endpoint URLs, remote model identifiers, and credential keys come strictly from catalog
//! entries; this crate holds no provider names or service addresses.

mod config;
mod engine;
mod errors;
mod http_worker;
pub mod model_facts;
mod probe;
mod transport;
mod wire;

pub use config::{BUNDLED_CONFIG, CloudLlmConfig};
pub use engine::CloudLlmEngine;
pub use model_facts::{
    CloudLlmSpec, ProtocolKind, capabilities_of, is_loopback_endpoint,
    normalize_chat_completions_endpoint, parse_model_spec,
};
pub use probe::{
    ConnectionTestFailure, ConnectionTestOutcome, ConnectionTestRequest, test_connection,
};
