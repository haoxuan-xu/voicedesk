//! Discovery of bundled speech-worker and language-model helper executables beside the app.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use asr_local::{BackendSpec, LlamaCppSpec, SherpaOnnxSpec};
use dictation_types::{AppError, AppResult, ProviderId};
use engine_worker::WorkerCommand;
use llm_local::SubprocessCommand;

pub(super) const ENGINE_WORKER_PROGRAM: &str = "engine-worker";
pub(super) const SYSTEM_SPEECH_ENGINE: &str = "system-speech";
pub(super) const SYSTEM_SPEECH_PROGRAM: &str = "system-speech";
pub(super) const SYSTEM_LLM_ENGINE: &str = "system-llm";
pub(super) const SYSTEM_LLM_PROGRAM: &str = "system-llm";
pub(super) const SYSTEM_TRANSLATE_ENGINE: &str = "system-translate";
pub(super) const SYSTEM_TRANSLATE_PROGRAM: &str = "system-translate";
pub(super) const LLAMA_CPP_LLM_ENGINE: &str = llm_local::LLAMA_CPP_ENGINE_ID;
pub(super) const LLAMA_CPP_LLM_PROGRAM: &str = "llama-cpp-llm";

/// Maps each engine to the worker program bundled beside the app, keeping only those present.
pub(super) fn workers_in(dir: &Path) -> BTreeMap<ProviderId, WorkerCommand> {
    let programs = [
        (SherpaOnnxSpec::new().engine_id(), ENGINE_WORKER_PROGRAM),
        (LlamaCppSpec::new().engine_id(), ENGINE_WORKER_PROGRAM),
        (ProviderId::new(SYSTEM_SPEECH_ENGINE), SYSTEM_SPEECH_PROGRAM),
    ];
    programs
        .into_iter()
        .filter_map(|(engine, program)| {
            WorkerCommand::in_dir(dir, program).map(|command| (engine, command))
        })
        .collect()
}

/// Maps each language-model engine to the helper program bundled beside the app, keeping only
/// those present.
pub(super) fn llm_helpers_in(dir: &Path) -> BTreeMap<ProviderId, SubprocessCommand> {
    let programs = [
        (ProviderId::new(SYSTEM_LLM_ENGINE), SYSTEM_LLM_PROGRAM),
        (
            ProviderId::new(SYSTEM_TRANSLATE_ENGINE),
            SYSTEM_TRANSLATE_PROGRAM,
        ),
        (ProviderId::new(LLAMA_CPP_LLM_ENGINE), LLAMA_CPP_LLM_PROGRAM),
    ];
    programs
        .into_iter()
        .filter_map(|(engine, program)| {
            SubprocessCommand::in_dir(dir, program).map(|command| (engine, command))
        })
        .collect()
}

fn current_program_dir() -> AppResult<PathBuf> {
    let me = std::env::current_exe().map_err(|err| {
        AppError::internal(format!("this program cannot tell where it is: {err}"))
    })?;
    Ok(me.parent().unwrap_or_else(|| Path::new("")).to_path_buf())
}

pub(super) fn workers_beside_current_program() -> AppResult<BTreeMap<ProviderId, WorkerCommand>> {
    Ok(workers_in(&current_program_dir()?))
}

pub(super) fn llm_helpers_beside_current_program()
-> AppResult<BTreeMap<ProviderId, SubprocessCommand>> {
    Ok(llm_helpers_in(&current_program_dir()?))
}
