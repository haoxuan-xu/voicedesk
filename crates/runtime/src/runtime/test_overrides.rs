use std::sync::Arc;

use asr_cloud::CloudAsrConfig;
use dictation_api::{AsrEngine, Clock, LlmEngine, SecretStore};
use dictation_types::{AppResult, ModelDescriptor, ModelId};

pub(crate) type LlmResolver = Arc<dyn Fn(&ModelId) -> Option<Arc<dyn LlmEngine>> + Send + Sync>;

pub(crate) type CloudEngineFactory = Arc<
    dyn Fn(
            ModelDescriptor,
            Arc<dyn SecretStore>,
            Arc<dyn Clock>,
            CloudAsrConfig,
        ) -> AppResult<Arc<dyn AsrEngine>>
        + Send
        + Sync,
>;

#[derive(Default)]
pub(crate) struct TestOverrides {
    pub specs: Option<Vec<Arc<dyn asr_local::BackendSpec>>>,
    pub backends: Option<Vec<Arc<dyn asr_local::ModelBackend>>>,
    pub splitter: Option<Arc<dyn pipeline::SpeechSplitter>>,
    pub llm_resolver: Option<LlmResolver>,
    pub cloud_engine_factory: Option<CloudEngineFactory>,
    pub clock: Option<Arc<dyn Clock>>,
}
