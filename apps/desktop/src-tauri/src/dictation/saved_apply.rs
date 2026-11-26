//! Converts persisted [`SavedDictation`] records into validated runtime settings and dynamic
//! cloud speech model descriptors.

use std::error::Error;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{
    AppError, AppResult, AsrEngineKind, AudioFormat, ChineseScript, DeviceId, InsertMethod,
    Language, Languages, LlmCapability, Mode, ModeId, ModeOutput, ModelDescriptor, ModelId,
    ModelKind, OutputTiming, PasteRestoreWaits, PasteShortcut, ProviderId, RecordingSource,
    validate_sound_cue_volume,
};
use model_store::ModelCatalog;
use pipeline::FillerLists;
use runtime::ModeSetup;
use text::TextConfig;

use crate::capsule::OverlayPosition;

use super::saved::{
    ASK_MODE_ID, ASK_MODE_NAME, Applied, SavedCloudAsr, SavedDictation, SavedFallback,
    TRANSLATE_MODE_ID, TRANSLATE_MODE_NAME,
};
use super::saved_hotkeys::build_runtime_hotkeys;

/// Canonical identity of an ASR selection (primary or fallback) used for exact engine+model
/// deduplication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::dictation) enum FallbackIdentity {
    System,
    Local(String),
    Cloud {
        provider: String,
        model: String,
        target: String,
    },
}

pub(in crate::dictation) fn fallback_identity(
    entry: &SavedFallback,
    catalog: &ModelCatalog,
) -> Option<FallbackIdentity> {
    match entry {
        SavedFallback::System => Some(FallbackIdentity::System),
        SavedFallback::Local { model_id } => {
            let trimmed = model_id.trim();
            (!trimmed.is_empty()).then(|| FallbackIdentity::Local(trimmed.to_owned()))
        }
        SavedFallback::Cloud {
            provider,
            model,
            region,
            endpoint,
        } => {
            let provider_trimmed = provider.trim();
            let model_trimmed = model.trim();
            if provider_trimmed.is_empty() || model_trimmed.is_empty() {
                return None;
            }
            let target = catalog
                .cloud_asr_provider(&ProviderId::new(provider_trimmed))
                .and_then(|descriptor| {
                    descriptor
                        .resolve_endpoint(region.as_deref(), endpoint.as_deref())
                        .ok()
                })
                .or_else(|| {
                    endpoint
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(ToOwned::to_owned)
                })
                .or_else(|| {
                    region
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_ascii_lowercase)
                })
                .unwrap_or_default();
            Some(FallbackIdentity::Cloud {
                provider: provider_trimmed.to_owned(),
                model: model_trimmed.to_owned(),
                target,
            })
        }
    }
}

pub(in crate::dictation) fn primary_fallback_identity(
    saved: &SavedDictation,
    catalog: &ModelCatalog,
) -> Option<FallbackIdentity> {
    let primary_engine = saved
        .engine
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|raw| raw.parse::<AsrEngineKind>().ok())?;
    match primary_engine {
        AsrEngineKind::System => Some(FallbackIdentity::System),
        AsrEngineKind::Local => saved
            .local_model
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| FallbackIdentity::Local(id.to_owned())),
        AsrEngineKind::Cloud => saved
            .cloud_asr
            .as_ref()
            .and_then(SavedFallback::from_cloud)
            .and_then(|entry| fallback_identity(&entry, catalog)),
    }
}

pub(in crate::dictation) fn normalize_saved_cloud_region(
    catalog: &ModelCatalog,
    cloud: &mut SavedCloudAsr,
) -> bool {
    let Some(provider) = catalog.cloud_asr_provider(&ProviderId::new(cloud.provider.trim())) else {
        return false;
    };
    let Ok(resolved_endpoint) =
        provider.resolve_endpoint(cloud.region.as_deref(), cloud.endpoint.as_deref())
    else {
        return false;
    };
    let canonical_region = cloud
        .region
        .as_deref()
        .and_then(|id| provider.region(id))
        .filter(|entry| entry.endpoint == resolved_endpoint)
        .or_else(|| provider.region_for_endpoint(&resolved_endpoint))
        .map(|entry| entry.id.clone());
    let mut changed = false;
    if cloud.region != canonical_region {
        cloud.region = canonical_region;
        changed = true;
    }
    if cloud.endpoint.as_deref() != Some(resolved_endpoint.as_str()) {
        cloud.endpoint = Some(resolved_endpoint);
        changed = true;
    }
    changed
}

fn format_error_chain(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str("; caused by: ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

fn push_unique_cloud_descriptor(
    descriptors: &mut Vec<ModelDescriptor>,
    descriptor: ModelDescriptor,
) {
    if !descriptors
        .iter()
        .any(|existing| existing.id == descriptor.id)
    {
        descriptors.push(descriptor);
    }
}

impl SavedDictation {
    #[cfg(test)]
    pub(crate) fn apply(
        &self,
        product: &ProductConfig,
        app_initial: &crate::InitialSettings,
    ) -> AppResult<Applied> {
        let catalog = ModelCatalog::from_json(super::CATALOG_FILE)?;
        self.apply_on_catalog(product, app_initial, DesktopPlatform::current(), &catalog)
    }

    #[cfg(test)]
    pub(crate) fn apply_on(
        &self,
        product: &ProductConfig,
        app_initial: &crate::InitialSettings,
        platform: DesktopPlatform,
    ) -> AppResult<Applied> {
        let catalog = ModelCatalog::from_json(super::CATALOG_FILE)?;
        self.apply_on_catalog(product, app_initial, platform, &catalog)
    }

    pub(crate) fn apply_on_catalog(
        &self,
        product: &ProductConfig,
        app_initial: &crate::InitialSettings,
        platform: DesktopPlatform,
        catalog: &ModelCatalog,
    ) -> AppResult<Applied> {
        let prompts = crate::i18n::default_prompts();
        self.apply_on_catalog_with_prompts(product, app_initial, platform, catalog, &prompts)
    }

    pub(crate) fn apply_on_catalog_with_prompts(
        &self,
        product: &ProductConfig,
        app_initial: &crate::InitialSettings,
        platform: DesktopPlatform,
        catalog: &ModelCatalog,
        prompts: &crate::i18n::DefaultPrompts,
    ) -> AppResult<Applied> {
        let mut settings = product
            .initial_settings
            .for_new_user_on(platform, Languages::parse(&self.languages.join("+"))?);
        let primary_engine = self
            .engine
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::parse::<AsrEngineKind>)
            .transpose()?;

        let system_model_id = catalog
            .entries()
            .iter()
            .find(|entry| entry.kind == ModelKind::Asr && entry.provided_by_system)
            .map(|entry| entry.id.clone());
        let local_model_id = self
            .local_model
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ModelId::new);
        let mut cloud_asrs: Vec<ModelDescriptor> = Vec::new();
        let primary_cloud = if primary_engine == Some(AsrEngineKind::Cloud) {
            resolve_cloud_descriptor(self.cloud_asr.as_ref(), catalog)
        } else {
            None
        };
        let primary_cloud_id = primary_cloud
            .as_ref()
            .map(|descriptor| descriptor.id.clone());
        if let Some(descriptor) = primary_cloud {
            push_unique_cloud_descriptor(&mut cloud_asrs, descriptor);
        }

        settings.asr_model_id = match primary_engine {
            Some(AsrEngineKind::System) => system_model_id.clone(),
            Some(AsrEngineKind::Local) => local_model_id,
            Some(AsrEngineKind::Cloud) => primary_cloud_id,
            None => None,
        };

        if let Some(primary_id) = &settings.asr_model_id {
            let mut fallback_model_ids = Vec::new();
            for entry in &self.fallbacks {
                let resolved_id = match entry {
                    SavedFallback::System => system_model_id.clone(),
                    SavedFallback::Local { model_id } => {
                        let trimmed = model_id.trim();
                        if trimmed.is_empty() {
                            log::warn!("Ignoring saved local fallback with blank model ID");
                            None
                        } else {
                            Some(ModelId::new(trimmed))
                        }
                    }
                    SavedFallback::Cloud { .. } => {
                        let cloud = entry.as_cloud();
                        resolve_cloud_descriptor(cloud.as_ref(), catalog).map(|descriptor| {
                            let id = descriptor.id.clone();
                            push_unique_cloud_descriptor(&mut cloud_asrs, descriptor);
                            id
                        })
                    }
                };
                if let Some(id) = resolved_id
                    && &id != primary_id
                    && !fallback_model_ids.contains(&id)
                {
                    fallback_model_ids.push(id);
                }
            }
            settings.asr_fallback_model_ids = fallback_model_ids;
        } else {
            settings.asr_fallback_model_ids = Vec::new();
        }
        settings.llm_model_id = self
            .llm_model
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ModelId::new);
        settings.preferred_device_id = self.microphone.as_deref().map(DeviceId::new);
        if let Some(mute) = self.mute_other_audio_while_recording {
            settings.mute_other_audio_while_recording = mute;
        }
        if let Some(enabled) = self.sound_cue_enabled {
            settings.sound_cue_enabled = enabled;
        }
        settings.output_device_id = self
            .output_device
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(DeviceId::new);
        if let Some(volume) = self.sound_cue_volume {
            validate_sound_cue_volume(volume)?;
            settings.sound_cue_volume = Some(volume);
        }
        if let Some(source) = &self.recording_source {
            settings.recording_source = Some(source.parse::<RecordingSource>()?);
        }
        settings.insert_method = Some(self.insert_method.parse::<InsertMethod>()?);
        if let Some(shortcut) = &self.paste_shortcut {
            settings.paste_shortcut = Some(shortcut.parse::<PasteShortcut>()?);
        }
        let paste_shortcut = settings
            .paste_shortcut
            .ok_or_else(|| AppError::validation("the product sets no paste shortcut"))?;
        if let Some(timing) = &self.output_timing {
            settings.output_timing = Some(timing.parse::<OutputTiming>()?);
        }
        settings.chinese_script = self
            .chinese_script
            .as_deref()
            .map(str::parse::<ChineseScript>)
            .transpose()?;
        settings.model_idle_unload_secs = self.model_idle_unload_secs;
        if let Some(enabled) = self.history_enabled {
            settings.history_enabled = enabled;
        }
        if let Some(retention) = self.history_retention_days {
            if retention == Some(0) {
                return Err(AppError::validation(
                    "historyRetentionDays must be above 0, or null to keep forever",
                ));
            }
            settings.history_retention_days = retention;
        }
        if let Some(retention) = self.audio_retention_days {
            settings.audio_retention_days = retention;
        }
        if let Some(format) = &self.audio_format {
            settings.audio_format = Some(format.parse::<AudioFormat>()?);
        }
        let waits = &self.paste_restore_waits;
        let paste_restore_waits = PasteRestoreWaits {
            quiet_after_read_ms: waits.quiet_after_read_ms,
            unread_timeout_ms: waits.unread_timeout_ms,
            after_failed_paste_ms: waits.after_failed_paste_ms,
        };
        settings.paste_restore_waits = paste_restore_waits;
        settings.hotkeys = build_runtime_hotkeys(&self.hotkeys, platform)?;
        let fillers = if self.remove_fillers {
            let built_in = product.package::<TextConfig>()?;
            let mut universal = built_in.universal_fillers;
            universal.extend(self.custom_fillers.iter().map(|f| f.word.trim().to_owned()));
            Some(FillerLists {
                universal,
                words: built_in.fillers,
            })
        } else {
            None
        };
        let correction_prompt = self.correction_enabled.then(|| {
            self.correction_prompt
                .clone()
                .unwrap_or_else(|| prompts.correction.clone())
        });
        let correction_dictionary_template = self
            .correction_enabled
            .then(|| app_initial.correction_dictionary_template.clone());
        let show_overlay = self.show_overlay.unwrap_or(app_initial.show_overlay);
        let overlay_position = self
            .overlay_position
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(app_initial.overlay_position.as_str())
            .parse::<OverlayPosition>()?;
        let learning_enabled = self
            .learning_enabled
            .unwrap_or(app_initial.learning_enabled);
        let translation_target_language = self
            .translation_target_language
            .as_deref()
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(Language::parse)
            .transpose()?;
        let translation_llm_model = self
            .translation_llm_model
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ModelId::new);
        let mut translate_mode = Mode::with_llm(
            ModeId::new(TRANSLATE_MODE_ID),
            TRANSLATE_MODE_NAME,
            prompts.translation.clone(),
        );
        translate_mode.target_language = translation_target_language;
        let ask_llm_model = self
            .ask_llm_model
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ModelId::new);
        let ask_mode = Mode::with_llm(ModeId::new(ASK_MODE_ID), ASK_MODE_NAME, prompts.ask.clone())
            .with_output(ModeOutput::DisplayOnly);
        let modes = vec![
            ModeSetup {
                mode: translate_mode,
                dictionary_template: Some(app_initial.translation_dictionary_template.clone()),
                llm_model_id: translation_llm_model,
                required_capability: Some(LlmCapability::Translate),
            },
            ModeSetup {
                mode: ask_mode,
                dictionary_template: Some(app_initial.ask_dictionary_template.clone()),
                llm_model_id: ask_llm_model,
                required_capability: Some(LlmCapability::Ask),
            },
        ];
        Ok(Applied {
            settings,
            cloud_asrs,
            fillers,
            paste_shortcut,
            paste_restore_waits,
            show_overlay,
            overlay_position,
            correction_prompt,
            correction_dictionary_template,
            learning_enabled,
            modes,
        })
    }
}

fn resolve_cloud_descriptor(
    cloud: Option<&SavedCloudAsr>,
    catalog: &ModelCatalog,
) -> Option<ModelDescriptor> {
    let cloud = cloud?;
    let provider_id = ProviderId::new(cloud.provider.trim());
    let Some(provider) = catalog.cloud_asr_provider(&provider_id) else {
        log::warn!(
            "Ignoring saved cloud ASR provider '{}' not found in catalog",
            cloud.provider
        );
        return None;
    };
    match provider
        .to_model_descriptor(
            &cloud.model,
            cloud.region.as_deref(),
            cloud.endpoint.as_deref(),
        )
        .and_then(|descriptor| {
            asr_cloud::parse_model_spec(&descriptor)?;
            Ok(descriptor)
        }) {
        Ok(descriptor) => Some(descriptor),
        Err(error) => {
            log::warn!(
                "Ignoring invalid saved cloud ASR configuration for '{}' (kind={}): {}",
                cloud.provider,
                error.kind.code(),
                format_error_chain(&error)
            );
            None
        }
    }
}
