use std::collections::BTreeMap;
use std::sync::Arc;

use dictation_api::{BoxStream, LlmEngine};
use dictation_types::{AppError, AppResult, LlmCaps, LlmChunk, LlmRequest, ModelId, ProviderId};

const ROUTED_LLM_ENGINE_ID: &str = "routed-llm";

/// Dispatches language-model requests to the connected engine matching `LlmRequest::model_id`
/// when correction and modes use different models at the same time.
pub(super) struct RoutedLlmEngine {
    engines: BTreeMap<ModelId, Arc<dyn LlmEngine>>,
}

impl RoutedLlmEngine {
    pub(super) fn new(engines: BTreeMap<ModelId, Arc<dyn LlmEngine>>) -> Self {
        Self { engines }
    }
}

impl LlmEngine for RoutedLlmEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new(ROUTED_LLM_ENGINE_ID)
    }

    fn capabilities(&self) -> LlmCaps {
        let supports_streaming = self
            .engines
            .values()
            .all(|engine| engine.capabilities().supports_streaming);
        let operates_locally = self
            .engines
            .values()
            .all(|engine| engine.capabilities().operates_locally);
        let mut caps = LlmCaps::new(operates_locally, supports_streaming);
        caps.max_context_tokens = self
            .engines
            .values()
            .filter_map(|engine| engine.capabilities().max_context_tokens)
            .min();
        caps
    }

    fn interrupt(&self) {
        for engine in self.engines.values() {
            engine.interrupt();
        }
    }

    fn complete(&self, req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        let Some(model_id) = req.model_id.as_ref() else {
            return Err(AppError::llm(
                "language-model request is missing model_id for multi-model routing",
            ));
        };
        let Some(engine) = self.engines.get(model_id) else {
            return Err(AppError::llm(format!(
                "language model {model_id} is not connected"
            )));
        };
        engine.complete(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubLlmEngine {
        id: &'static str,
        caps: LlmCaps,
    }

    impl LlmEngine for StubLlmEngine {
        fn id(&self) -> ProviderId {
            ProviderId::new(self.id)
        }

        fn capabilities(&self) -> LlmCaps {
            self.caps.clone()
        }

        fn interrupt(&self) {}

        fn complete(&self, _req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
            Err(AppError::unsupported("not used in capability test"))
        }
    }

    #[test]
    fn routed_llm_capabilities_preserve_operates_locally_and_supports_streaming() {
        let mut local_streaming = LlmCaps::new(true, true);
        local_streaming.max_context_tokens = Some(2);
        let mut cloud_streaming = LlmCaps::new(false, true);
        cloud_streaming.max_context_tokens = Some(1);

        let mixed_locality = RoutedLlmEngine::new(BTreeMap::from([
            (
                ModelId::new("local"),
                Arc::new(StubLlmEngine {
                    id: "local-llm",
                    caps: local_streaming.clone(),
                }) as Arc<dyn LlmEngine>,
            ),
            (
                ModelId::new("cloud"),
                Arc::new(StubLlmEngine {
                    id: "cloud-llm",
                    caps: cloud_streaming,
                }) as Arc<dyn LlmEngine>,
            ),
        ]));
        let caps = mixed_locality.capabilities();
        assert!(!caps.operates_locally);
        assert!(caps.supports_streaming);
        assert_eq!(caps.max_context_tokens, Some(1));

        let local_non_streaming = LlmCaps::new(true, false);
        let mixed_streaming = RoutedLlmEngine::new(BTreeMap::from([
            (
                ModelId::new("local-stream"),
                Arc::new(StubLlmEngine {
                    id: "local-stream",
                    caps: local_streaming,
                }) as Arc<dyn LlmEngine>,
            ),
            (
                ModelId::new("local-batch"),
                Arc::new(StubLlmEngine {
                    id: "local-batch",
                    caps: local_non_streaming,
                }) as Arc<dyn LlmEngine>,
            ),
        ]));
        let caps = mixed_streaming.capabilities();
        assert!(caps.operates_locally);
        assert!(!caps.supports_streaming);
        assert_eq!(caps.max_context_tokens, Some(2));
    }
}
