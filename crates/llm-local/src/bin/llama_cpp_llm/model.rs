use std::mem::ManuallyDrop;
use std::num::NonZeroU32;
use std::ptr;
use std::sync::OnceLock;

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::{
    LlamaBackendDeviceType, LogOptions, list_llama_ggml_backend_devices, send_logs_to_tracing,
};
use llm_local::wire::{UnavailableReason, WireError, WireMessage, WireRole};
use llm_local::{RenderOptions, render_chat_prompt};

use crate::args::HelperConfig;

const PROVIDER_CPU: &str = "cpu";
const PROVIDER_GPU: &str = "gpu";
const PROVIDER_METAL: &str = "metal";
/// The native graphics backend registers under this short name.
const BACKEND_MTL: &str = "MTL";

pub(crate) struct Unavailable {
    pub reason: UnavailableReason,
    pub detail: String,
}

impl Unavailable {
    pub(crate) fn into_wire_error(self) -> WireError {
        let (kind, retryable) = match self.reason {
            UnavailableReason::UnsupportedOsVersion
            | UnavailableReason::FeatureDisabled
            | UnavailableReason::UnsupportedHardware => ("unsupported", false),
            UnavailableReason::ModelNotReady => ("modelStore", true),
            UnavailableReason::Other => ("llmEngine", false),
        };
        WireError {
            kind: kind.to_owned(),
            message: self.detail,
            retryable: Some(retryable),
        }
    }
}

struct DeviceChoice {
    /// Empty disables GPU devices explicitly instead of letting the backend pick one.
    device_indices: Vec<usize>,
    gpu_layers: u32,
    use_gpu: bool,
}

/// Keeps the reusable inference context alongside the model it borrows from, dropping the
/// context before the model is freed.
pub(crate) struct LoadedModel {
    pub ctx: ManuallyDrop<LlamaContext<'static>>,
    pub model: Box<LlamaModel>,
}

impl LoadedModel {
    fn new(
        model: Box<LlamaModel>,
        backend: &LlamaBackend,
        ctx_params: LlamaContextParams,
    ) -> Result<Self, String> {
        // SAFETY: `model` is heap-allocated and stored in `Self`, and `Drop` frees `ctx` before
        let model_ref: &'static LlamaModel = unsafe { &*ptr::from_ref(model.as_ref()) };
        let ctx = model_ref
            .new_context(backend, ctx_params)
            .map_err(|err| format!("failed to create inference context: {err}"))?;
        Ok(Self {
            ctx: ManuallyDrop::new(ctx),
            model,
        })
    }
}

impl Drop for LoadedModel {
    fn drop(&mut self) {
        // SAFETY: `ctx` is dropped strictly before `self.model` and never accessed afterwards.
        unsafe {
            ManuallyDrop::drop(&mut self.ctx);
        }
    }
}

fn shared_backend() -> Result<&'static LlamaBackend, String> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            send_logs_to_tracing(LogOptions::default().with_logs_enabled(false));
            LlamaBackend::init().map_err(|err| err.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn select_device(device_spec: &str, gpu_layers: u32) -> Result<DeviceChoice, Unavailable> {
    let provider = device_spec.trim();
    if provider.eq_ignore_ascii_case(PROVIDER_CPU) {
        return Ok(DeviceChoice {
            device_indices: Vec::new(),
            gpu_layers: 0,
            use_gpu: false,
        });
    }

    let devices = list_llama_ggml_backend_devices();
    let target_backend = if provider.eq_ignore_ascii_case(PROVIDER_METAL) {
        BACKEND_MTL
    } else {
        provider
    };
    let indices: Vec<usize> = if provider.eq_ignore_ascii_case(PROVIDER_GPU) {
        devices
            .iter()
            .filter(|dev| {
                matches!(
                    dev.device_type,
                    LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
                )
            })
            .map(|dev| dev.index)
            .collect()
    } else {
        devices
            .iter()
            .filter(|dev| {
                dev.device_type != LlamaBackendDeviceType::Cpu
                    && (dev.backend.eq_ignore_ascii_case(target_backend)
                        || dev.name.eq_ignore_ascii_case(provider))
            })
            .map(|dev| dev.index)
            .collect()
    };

    if indices.is_empty() {
        return Err(Unavailable {
            reason: UnavailableReason::UnsupportedHardware,
            detail: format!("compute device '{provider}' is not available on this machine"),
        });
    }

    Ok(DeviceChoice {
        device_indices: indices,
        gpu_layers,
        use_gpu: gpu_layers > 0,
    })
}

pub(crate) fn load_model(config: &HelperConfig) -> Result<LoadedModel, Unavailable> {
    if !config.model_path.is_file() {
        return Err(Unavailable {
            reason: UnavailableReason::ModelNotReady,
            detail: format!(
                "model file does not exist or is not readable: '{}'",
                config.model_path.display()
            ),
        });
    }

    let backend = shared_backend().map_err(|err| Unavailable {
        reason: UnavailableReason::Other,
        detail: format!("failed to initialise the inference backend: {err}"),
    })?;
    let device = select_device(&config.device, config.gpu_layers)?;

    let model_params = LlamaModelParams::default()
        .with_n_gpu_layers(device.gpu_layers)
        .with_devices(&device.device_indices)
        .map_err(|err| Unavailable {
            reason: UnavailableReason::UnsupportedHardware,
            detail: format!("failed to select compute device: {err}"),
        })?;

    let model = Box::new(
        LlamaModel::load_from_file(backend, &config.model_path, &model_params).map_err(|err| {
            Unavailable {
                reason: UnavailableReason::Other,
                detail: format!(
                    "failed to load model from '{}': {err}",
                    config.model_path.display()
                ),
            }
        })?,
    );

    let probe = render_chat_prompt(
        config.family,
        &[WireMessage {
            role: WireRole::User,
            content: String::new(),
        }],
        RenderOptions {
            disable_thinking: config.disable_thinking,
        },
    )
    .map_err(|detail| Unavailable {
        reason: UnavailableReason::Other,
        detail,
    })?;
    let probe_tokens = model.vocab().tokenize(probe.as_bytes(), false, true);
    if probe_tokens.is_empty() {
        return Err(Unavailable {
            reason: UnavailableReason::Other,
            detail: format!(
                "family '{}' prompt template produced zero tokens for this model",
                config.family
            ),
        });
    }

    let threads = i32::try_from(config.threads).unwrap_or(1);
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(config.context_length))
        .with_n_batch(config.batch_size)
        .with_n_ubatch(config.batch_size)
        .with_n_threads(threads)
        .with_n_threads_batch(threads)
        .with_offload_kqv(device.use_gpu)
        .with_op_offload(device.use_gpu)
        .with_no_perf(true);

    LoadedModel::new(model, backend, ctx_params).map_err(|detail| Unavailable {
        reason: UnavailableReason::Other,
        detail,
    })
}
