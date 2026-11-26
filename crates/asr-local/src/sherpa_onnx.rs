use std::path::Path;
use std::sync::{Mutex, PoisonError};

use dictation_types::{AppError, AppResult, AsrOptions, CancelToken, ModelDescriptor, ProviderId};
use sherpa_onnx::{
    OfflineFunASRNanoModelConfig, OfflineQwen3ASRModelConfig, OfflineRecognizer,
    OfflineRecognizerConfig, OfflineSenseVoiceModelConfig, OfflineTransducerModelConfig,
    OfflineWhisperModelConfig,
};

use crate::language_names::LanguageNames;
use crate::sherpa_onnx_spec::{Limits, ModelFamily, ParsedModel, SherpaOnnxSpec, parse_model};
use crate::spoken_text::spoken_text;
use crate::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};

const WHISPER_TASK: &str = "transcribe";
const NEMO_TRANSDUCER_TYPE: &str = "nemo_transducer";

const OPTION_LANGUAGE: &str = "language";

#[derive(Debug, Clone, Copy, Default)]
pub struct SherpaOnnxBackend;

impl SherpaOnnxBackend {
    pub fn new() -> Self {
        Self
    }
}

fn recognizer_config(parsed: ParsedModel) -> (OfflineRecognizerConfig, Limits) {
    let mut config = OfflineRecognizerConfig::default();
    match parsed.family {
        ModelFamily::Qwen3Asr {
            conv_frontend,
            encoder,
            decoder,
            tokenizer,
            max_total_len,
            max_new_tokens,
            temperature,
            top_p,
            seed,
            feature_dim,
        } => {
            config.model_config.qwen3_asr = OfflineQwen3ASRModelConfig {
                conv_frontend: Some(conv_frontend),
                encoder: Some(encoder),
                decoder: Some(decoder),
                tokenizer: Some(tokenizer),
                max_total_len,
                max_new_tokens,
                temperature,
                top_p,
                seed,
                hotwords: None,
            };
            config.feat_config.feature_dim = feature_dim;
        }
        ModelFamily::SenseVoice {
            model,
            tokens,
            use_itn,
        } => {
            config.model_config.sense_voice = OfflineSenseVoiceModelConfig {
                model: Some(model),
                language: None,
                use_itn,
            };
            config.model_config.tokens = Some(tokens);
        }
        ModelFamily::Whisper {
            encoder,
            decoder,
            tokens,
            tail_paddings,
        } => {
            config.model_config.whisper = OfflineWhisperModelConfig {
                encoder: Some(encoder),
                decoder: Some(decoder),
                language: None,
                task: Some(WHISPER_TASK.to_owned()),
                tail_paddings,
                ..OfflineWhisperModelConfig::default()
            };
            config.model_config.tokens = Some(tokens);
        }
        ModelFamily::NemoTransducer {
            encoder,
            decoder,
            joiner,
            tokens,
            decoding_method,
        } => {
            config.model_config.transducer = OfflineTransducerModelConfig {
                encoder: Some(encoder),
                decoder: Some(decoder),
                joiner: Some(joiner),
            };
            config.model_config.tokens = Some(tokens);
            config.model_config.model_type = Some(NEMO_TRANSDUCER_TYPE.to_owned());
            config.decoding_method = Some(decoding_method);
        }
        ModelFamily::FunAsrNano {
            encoder_adaptor,
            llm,
            embedding,
            tokenizer,
            system_prompt,
            user_prompt,
            max_new_tokens,
            temperature,
            top_p,
            seed,
            use_itn,
        } => {
            config.model_config.funasr_nano = OfflineFunASRNanoModelConfig {
                encoder_adaptor: Some(encoder_adaptor),
                llm: Some(llm),
                embedding: Some(embedding),
                tokenizer: Some(tokenizer),
                system_prompt: Some(system_prompt),
                user_prompt: Some(user_prompt),
                max_new_tokens,
                temperature,
                top_p,
                seed,
                language: None,
                itn: i32::from(use_itn),
                hotwords: None,
            };
        }
    }
    config.feat_config.sample_rate = parsed.sample_rate;
    (config, parsed.limits)
}

impl BackendSpec for SherpaOnnxBackend {
    fn engine_id(&self) -> ProviderId {
        SherpaOnnxSpec::new().engine_id()
    }

    fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        SherpaOnnxSpec::new().check(model)
    }
}

impl ModelBackend for SherpaOnnxBackend {
    fn load(
        &self,
        model: &ModelDescriptor,
        dir: &Path,
        tuning: &RecognitionTuning,
        cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("loading the model was stopped"));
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
        let provider = tuning.execution_provider_for(&self.engine_id())?.to_owned();
        let (mut config, limits) = recognizer_config(parsed);
        config.model_config.num_threads = i32::try_from(tuning.threads()).unwrap_or(1);
        config.model_config.provider = Some(provider);
        let recognizer = OfflineRecognizer::create(&config).ok_or_else(|| {
            log::error!(
                target: "voicedeck::asr_local",
                "offline recognizer creation failed model={} provider={}",
                model.id,
                config.model_config.provider.as_deref().unwrap_or("unknown")
            );
            AppError::asr(format!(
                "the engine could not load model {} from '{}'",
                model.id,
                dir.display()
            ))
        })?;
        Ok(Box::new(LoadedRecognizer {
            recognizer: Mutex::new(recognizer),
            limits,
            language_names,
        }))
    }
}

struct LoadedRecognizer {
    /// One recognition at a time: running several at once on one model is no faster.
    recognizer: Mutex<OfflineRecognizer>,
    limits: Limits,
    language_names: LanguageNames,
}

impl SpeechModel for LoadedRecognizer {
    fn recognise(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<String> {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("the recognition was stopped"));
        }
        let rate = i32::try_from(sample_rate_hz)
            .map_err(|_| AppError::validation("the sample rate is too high for the engine"))?;
        let recognizer = self
            .recognizer
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let stream = recognizer.create_stream();
        if let Some(language) = self.language_names.hint_for(opts) {
            stream.set_option(OPTION_LANGUAGE, language);
        }
        stream.accept_waveform(rate, samples);
        recognizer.decode(&stream);
        let result = stream.get_result().ok_or_else(|| {
            log::error!(
                target: "voicedeck::asr_local",
                "offline recognizer returned no result sample_rate_hz={} samples={}",
                sample_rate_hz,
                samples.len()
            );
            AppError::asr("the engine returned no result")
        })?;
        if self
            .limits
            .max_new_tokens
            .is_some_and(|most| result.tokens.len() >= most)
        {
            return Err(AppError::asr(
                "the recording holds more speech than the model can write out at once",
            ));
        }
        Ok(spoken_text(&result.text))
    }
}
