use std::error::Error;

use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, ErrorKind, Languages, ModelId, RequestRoute,
    Transcript,
};

use super::{EngineEntry, STAGE_ASR};

pub(crate) fn format_error_chain(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str("; caused by: ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// Keeps only the languages supported by `caps`, preserving the user's preference order.
/// Returns `None` when none of the configured languages are supported.
pub(crate) fn filter_supported_languages(
    caps: &AsrCaps,
    languages: &Languages,
) -> Option<Languages> {
    let supported: Vec<_> = languages
        .iter()
        .filter(|language| caps.supports_language(language))
        .cloned()
        .collect();
    Languages::new(supported).ok()
}

/// Filters languages to those the engine supports in user order and trims optional request
/// enhancements the engine does not declare support for. Returns an error when the engine cannot
/// serve any supported subset of the requested languages.
pub(crate) fn adapt_options(entry: &EngineEntry, opts: &AsrOptions) -> AppResult<AsrOptions> {
    let mut adapted = opts.clone();
    let Some(filtered) = filter_supported_languages(&entry.caps, &opts.languages) else {
        return Err(AppError::unsupported_language(format!(
            "engine {} does not support any of {}",
            entry.engine.id(),
            opts.languages
        )));
    };
    if let Some(restriction) = entry.caps.check_languages(&filtered).into_iter().next() {
        return Err(AppError::new(
            restriction.error_kind(),
            format!(
                "engine {} cannot recognise {filtered}: {restriction:?}",
                entry.engine.id()
            ),
        ));
    }
    adapted.languages = filtered;
    if !entry.caps.supports_hotwords {
        adapted.hotwords.clear();
    }
    if !entry.caps.supports_per_segment_language {
        adapted.per_segment_language = false;
    }
    if !entry.caps.supports_streaming {
        adapted.streaming = false;
    }
    Ok(adapted)
}

pub(crate) fn route_for_entry(
    stage: &str,
    entry: &EngineEntry,
    model_id: Option<ModelId>,
) -> RequestRoute {
    let provider_id = entry.engine.id();
    if entry.caps.operates_locally {
        RequestRoute::local(stage, provider_id, model_id)
    } else {
        let endpoint = provider_id.as_str().to_owned();
        RequestRoute::remote(stage, provider_id, model_id, endpoint)
    }
}

pub(crate) fn attach_routes(
    transcript: &mut Transcript,
    failed_routes: &[RequestRoute],
    winner: &EngineEntry,
    model_id: Option<ModelId>,
    used_fallback: bool,
    primary_failure_kind: Option<ErrorKind>,
) {
    if transcript.request_routes.is_empty() {
        let resolved_model_id = winner.model_id.clone().or(model_id);
        transcript.add_route(route_for_entry(STAGE_ASR, winner, resolved_model_id));
    }
    if !failed_routes.is_empty() {
        let mut combined =
            Vec::with_capacity(failed_routes.len() + transcript.request_routes.len());
        combined.extend(failed_routes.iter().cloned());
        combined.append(&mut transcript.request_routes);
        transcript.request_routes = combined;
    }
    transcript.used_fallback = used_fallback;
    transcript.primary_failure_kind = if used_fallback {
        primary_failure_kind
    } else {
        None
    };
}
