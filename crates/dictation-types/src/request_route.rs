use crate::{ModelId, ProviderId};

/// Lets the user see what left the device and why any fallback step was skipped or switched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestRoute {
    pub stage: String,
    pub provider_id: ProviderId,
    pub model_id: Option<ModelId>,
    /// `None` when the request stayed on the device.
    pub endpoint: Option<String>,
    /// Optional diagnostic reason (for example why a fallback candidate was skipped).
    pub reason: Option<String>,
}

impl RequestRoute {
    pub fn local(
        stage: impl Into<String>,
        provider_id: ProviderId,
        model_id: Option<ModelId>,
    ) -> Self {
        Self {
            stage: stage.into(),
            provider_id,
            model_id,
            endpoint: None,
            reason: None,
        }
    }

    pub fn remote(
        stage: impl Into<String>,
        provider_id: ProviderId,
        model_id: Option<ModelId>,
        endpoint: impl Into<String>,
    ) -> Self {
        Self {
            stage: stage.into(),
            provider_id,
            model_id,
            endpoint: Some(endpoint.into()),
            reason: None,
        }
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    pub fn is_local(&self) -> bool {
        self.endpoint.is_none()
    }
}
