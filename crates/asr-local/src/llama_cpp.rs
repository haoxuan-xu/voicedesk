use std::ffi::CString;
use std::mem::ManuallyDrop;
use std::num::NonZeroU32;
use std::path::Path;
use std::ptr;
use std::sync::{Mutex, OnceLock, PoisonError};

use dictation_types::{AppError, AppResult, AsrOptions, CancelToken, ModelDescriptor, ProviderId};
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaChatTemplate, LlamaModel};
use llama_cpp_2::mtmd::{
    MtmdBitmap, MtmdContext, MtmdContextParams, MtmdInputText, mtmd_default_marker,
};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::{
    LlamaBackendDeviceType, LogOptions, list_llama_ggml_backend_devices, send_logs_to_tracing,
};

use crate::language_names::LanguageNames;
use crate::llama_cpp_spec::{LlamaCppSpec, parse_model};
use crate::spoken_text::{TEXT_TAG, spoken_text};
use crate::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};

const PROVIDER_CPU: &str = "cpu";
const PROVIDER_GPU: &str = "gpu";
const PROVIDER_METAL: &str = "metal";
/// The native graphics backend registers under this short name.
const BACKEND_MTL: &str = "MTL";

const ROLE_SYSTEM: &str = "system";
const ROLE_USER: &str = "user";
const LANGUAGE_PREFIX: &str = "language ";

/// Process-wide backend handle: the underlying library allows only one live initialisation at a
/// time, so keeping it initialised avoids errors across repeated loads and unloads.
fn shared_backend() -> AppResult<&'static LlamaBackend> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            send_logs_to_tracing(LogOptions::default().with_logs_enabled(false));
            LlamaBackend::init().map_err(|err| err.to_string())
        })
        .as_ref()
        .map_err(|err| AppError::asr(format!("failed to initialise the inference backend: {err}")))
}

struct DeviceChoice {
    /// Empty disables GPU devices explicitly instead of letting the backend pick one.
    device_indices: Vec<usize>,
    gpu_layers: u32,
    use_gpu: bool,
}

fn select_device(execution_provider: &str, gpu_layers: u32) -> AppResult<DeviceChoice> {
    let provider = execution_provider.trim();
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
        return Err(AppError::unsupported(format!(
            "execution provider '{provider}' is not available on this machine"
        )));
    }
    Ok(DeviceChoice {
        device_indices: indices,
        gpu_layers,
        use_gpu: gpu_layers > 0,
    })
}

/// Keeps the reusable inference context alongside the model it borrows from, dropping both
/// contexts before the model is freed.
struct InferenceState {
    ctx: ManuallyDrop<LlamaContext<'static>>,
    mtmd_ctx: ManuallyDrop<MtmdContext>,
    model: Box<LlamaModel>,
}

impl InferenceState {
    fn new(
        model: Box<LlamaModel>,
        mtmd_ctx: MtmdContext,
        backend: &LlamaBackend,
        ctx_params: LlamaContextParams,
    ) -> AppResult<Self> {
        // SAFETY: `model` is heap-allocated and stored in `Self`, and `Drop` frees `ctx` and
        let model_ref: &'static LlamaModel = unsafe { &*ptr::from_ref(model.as_ref()) };
        let ctx = model_ref
            .new_context(backend, ctx_params)
            .map_err(|err| AppError::asr(format!("failed to create inference context: {err}")))?;
        Ok(Self {
            ctx: ManuallyDrop::new(ctx),
            mtmd_ctx: ManuallyDrop::new(mtmd_ctx),
            model,
        })
    }
}

impl Drop for InferenceState {
    fn drop(&mut self) {
        // SAFETY: `ctx` and `mtmd_ctx` are dropped strictly before `self.model` and never read
        unsafe {
            ManuallyDrop::drop(&mut self.ctx);
            ManuallyDrop::drop(&mut self.mtmd_ctx);
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LlamaCppBackend;

impl LlamaCppBackend {
    pub fn new() -> Self {
        Self
    }
}

impl BackendSpec for LlamaCppBackend {
    fn engine_id(&self) -> ProviderId {
        LlamaCppSpec::new().engine_id()
    }

    fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        LlamaCppSpec::new().check(model)
    }
}

impl ModelBackend for LlamaCppBackend {
    fn load(
        &self,
        model: &ModelDescriptor,
        dir: &Path,
        tuning: &RecognitionTuning,
        cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        let stopped = || AppError::cancelled("loading the model was stopped");
        if cancel.is_cancelled() {
            return Err(stopped());
        }
        let parsed = parse_model(model, dir)?;
        let language_names = LanguageNames::of(model)?;
        for (name, relative) in &model.named_paths {
            if !dir.join(relative).exists() {
                return Err(AppError::model(format!(
                    "model {} is missing '{name}' at '{relative}'",
                    model.id
                )));
            }
        }

        let provider = tuning.execution_provider_for(&self.engine_id())?;
        let backend = shared_backend()?;
        let device = select_device(provider, parsed.gpu_layers)?;
        let threads = i32::try_from(tuning.threads()).unwrap_or(1);

        let cancel_for_load = cancel.clone();
        let model_params = LlamaModelParams::default()
            .with_n_gpu_layers(device.gpu_layers)
            .with_devices(&device.device_indices)
            .map_err(|err| AppError::asr(format!("failed to select compute device: {err}")))?
            .with_progress_callback(move |_| !cancel_for_load.is_cancelled());

        let loaded_model = Box::new(
            LlamaModel::load_from_file(backend, &parsed.model_path, &model_params).map_err(
                |err| {
                    if cancel.is_cancelled() {
                        stopped()
                    } else {
                        AppError::asr(format!(
                            "the engine could not load model {} from '{}': {err}",
                            model.id,
                            dir.display()
                        ))
                    }
                },
            )?,
        );

        if cancel.is_cancelled() {
            return Err(stopped());
        }

        let chat_template = loaded_model.chat_template(None).map_err(|err| {
            AppError::model(format!(
                "model {} has no usable chat template: {err}",
                model.id
            ))
        })?;

        let media_marker = CString::new(mtmd_default_marker())
            .map_err(|err| AppError::internal(format!("invalid media marker: {err}")))?;
        let mtmd_params = MtmdContextParams {
            use_gpu: device.use_gpu,
            print_timings: false,
            n_threads: threads,
            media_marker,
            image_min_tokens: -1,
            image_max_tokens: -1,
        };
        let mtmd_ctx =
            MtmdContext::init_from_file(&parsed.mmproj_path, &loaded_model, &mtmd_params).map_err(
                |err| {
                    AppError::asr(format!(
                        "the engine could not load the audio projector for model {}: {err}",
                        model.id
                    ))
                },
            )?;

        if !mtmd_ctx.support_audio() {
            return Err(AppError::model(format!(
                "model {} projector does not support audio input",
                model.id
            )));
        }
        if let Some(projector_rate) = mtmd_ctx.get_audio_sample_rate()
            && projector_rate != parsed.sample_rate_hz
        {
            return Err(AppError::model(format!(
                "model {} expects {projector_rate} Hz audio, not the {} Hz declared in the catalog",
                model.id, parsed.sample_rate_hz
            )));
        }

        if cancel.is_cancelled() {
            return Err(stopped());
        }

        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(parsed.context_length))
            .with_n_batch(parsed.batch_size)
            .with_n_threads(threads)
            .with_n_threads_batch(threads)
            .with_offload_kqv(device.use_gpu)
            .with_op_offload(device.use_gpu)
            .with_no_perf(true);
        let state = InferenceState::new(loaded_model, mtmd_ctx, backend, ctx_params)?;

        Ok(Box::new(LoadedLlamaModel {
            state: Mutex::new(state),
            chat_template,
            sample_rate_hz: parsed.sample_rate_hz,
            context_length: parsed.context_length,
            batch_size: parsed.batch_size,
            max_new_tokens: parsed.max_new_tokens,
            temperature: parsed.temperature,
            seed: parsed.seed,
            language_names,
        }))
    }
}

struct LoadedLlamaModel {
    /// One recognition at a time: both decoding and audio chunk evaluation mutate context state.
    state: Mutex<InferenceState>,
    chat_template: LlamaChatTemplate,
    sample_rate_hz: u32,
    context_length: u32,
    batch_size: u32,
    max_new_tokens: u32,
    temperature: f32,
    seed: u32,
    language_names: LanguageNames,
}

impl LoadedLlamaModel {
    fn build_prompt(&self, model: &LlamaModel, opts: &AsrOptions) -> AppResult<String> {
        let messages = [
            LlamaChatMessage::new(ROLE_SYSTEM.to_owned(), String::new()).map_err(|err| {
                AppError::internal(format!("failed to build system message: {err}"))
            })?,
            LlamaChatMessage::new(ROLE_USER.to_owned(), mtmd_default_marker().to_owned()).map_err(
                |err| AppError::internal(format!("failed to build user message: {err}")),
            )?,
        ];
        let mut prompt = model
            .apply_chat_template(&self.chat_template, &messages, true)
            .map_err(|err| AppError::asr(format!("failed to format chat prompt: {err}")))?;
        if let Some(language) = self.language_names.hint_for(opts) {
            prompt.push_str(LANGUAGE_PREFIX);
            prompt.push_str(language);
            prompt.push_str(TEXT_TAG);
        }
        Ok(prompt)
    }

    fn make_sampler(&self) -> LlamaSampler {
        if self.temperature == 0.0 {
            LlamaSampler::chain_simple([LlamaSampler::greedy()])
        } else {
            LlamaSampler::chain_simple([
                LlamaSampler::temp(self.temperature),
                LlamaSampler::dist(self.seed),
            ])
        }
    }
}

impl SpeechModel for LoadedLlamaModel {
    fn recognise(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<String> {
        let stopped = || AppError::cancelled("the recognition was stopped");
        if cancel.is_cancelled() {
            return Err(stopped());
        }
        if sample_rate_hz != self.sample_rate_hz {
            return Err(AppError::validation(format!(
                "expected {} Hz audio, got {sample_rate_hz} Hz",
                self.sample_rate_hz
            )));
        }
        if samples.is_empty() {
            return Ok(String::new());
        }

        let bitmap = MtmdBitmap::from_audio_data(samples)
            .map_err(|err| AppError::asr(format!("failed to prepare audio samples: {err}")))?;

        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if cancel.is_cancelled() {
            return Err(stopped());
        }

        let state = &mut *guard;
        state.ctx.clear_kv_cache();

        let prompt = self.build_prompt(&state.model, opts)?;
        let input_text = MtmdInputText {
            text: prompt,
            add_special: false,
            parse_special: true,
        };
        let chunks = state
            .mtmd_ctx
            .tokenize(input_text, &[&bitmap])
            .map_err(|err| AppError::asr(format!("failed to tokenise audio input: {err}")))?;
        let prompt_positions = chunks.total_positions();
        if prompt_positions < 0
            || u32::try_from(prompt_positions).unwrap_or(u32::MAX) >= self.context_length
        {
            return Err(AppError::asr(
                "the audio input is longer than the model's context length allows",
            ));
        }

        if cancel.is_cancelled() {
            return Err(stopped());
        }
        let batch_size_i32 = i32::try_from(self.batch_size)
            .map_err(|_| AppError::validation("batchSize exceeds engine limits"))?;
        let start_pos = chunks
            .eval_chunks(
                &mut state.mtmd_ctx,
                &mut state.ctx,
                0,
                0,
                batch_size_i32,
                true,
            )
            .map_err(|err| AppError::asr(format!("failed to encode audio input: {err}")))?;

        let mut sampler = self.make_sampler();
        let mut batch = LlamaBatch::new(1, 1);
        let vocab = state.model.vocab();
        let mut raw_bytes = Vec::new();
        let mut ended = false;
        let context_limit = i32::try_from(self.context_length).unwrap_or(i32::MAX);
        let max_new_tokens = usize::try_from(self.max_new_tokens).unwrap_or(usize::MAX);

        for n_past in (start_pos..).take(max_new_tokens) {
            if cancel.is_cancelled() {
                state.ctx.clear_kv_cache();
                return Err(stopped());
            }
            let token = sampler.sample(&state.ctx, -1);
            sampler.accept(token);
            if vocab.is_eog(token) {
                ended = true;
                break;
            }
            vocab.token_to_piece_into(token, &mut raw_bytes, true, None);
            if n_past >= context_limit {
                state.ctx.clear_kv_cache();
                return Err(AppError::asr(
                    "the recording holds more speech than the model's context length allows",
                ));
            }
            batch.clear();
            batch
                .add(token, n_past, &[0], true)
                .map_err(|err| AppError::asr(format!("failed to queue next token: {err}")))?;
            state
                .ctx
                .decode(&mut batch)
                .map_err(|err| AppError::asr(format!("failed to decode next token: {err}")))?;
        }

        if !ended {
            let next = sampler.sample(&state.ctx, -1);
            if vocab.is_eog(next) {
                ended = true;
            }
        }
        state.ctx.clear_kv_cache();

        if !ended {
            return Err(AppError::asr(
                "the recording holds more speech than the model can write out at once",
            ));
        }

        let raw_text = String::from_utf8_lossy(&raw_bytes);
        Ok(spoken_text(&raw_text))
    }
}
