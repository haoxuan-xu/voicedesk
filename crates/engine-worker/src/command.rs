use std::collections::BTreeMap;
use std::env::{consts::EXE_SUFFIX, current_exe};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use asr_local::{BackendSpec, ModelBackend};
use dictation_types::{AppError, AppResult, ProviderId};

use crate::client::WorkerBackend;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerCommand {
    pub program: PathBuf,
}

impl WorkerCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    /// Looks for `name` (without the platform's executable suffix) inside `dir`.
    pub fn in_dir(dir: &Path, name: &str) -> Option<Self> {
        let program = dir.join(format!("{name}{EXE_SUFFIX}"));
        program.is_file().then(|| Self::new(program))
    }

    /// Where an installed application keeps `name` (without the platform's executable suffix).
    /// Fails when it is not there.
    pub fn beside_current_program(name: &str) -> AppResult<Self> {
        let me = current_exe().map_err(|err| {
            AppError::internal(format!("this program cannot tell where it is: {err}"))
        })?;
        let dir = me.parent().unwrap_or_else(|| Path::new(""));
        Self::in_dir(dir, name).ok_or_else(|| {
            AppError::not_found(format!(
                "the recognition worker is not at '{}'",
                dir.join(format!("{name}{EXE_SUFFIX}")).display()
            ))
        })
    }
}

/// Pairs each engine specification with its worker command; engines without a command are
/// omitted.
pub fn isolated_backends_for(
    specs: impl IntoIterator<Item = Arc<dyn BackendSpec>>,
    commands: &BTreeMap<ProviderId, WorkerCommand>,
) -> Vec<Arc<dyn ModelBackend>> {
    specs
        .into_iter()
        .filter_map(|spec| {
            let command = commands.get(&spec.engine_id())?.clone();
            Some(Arc::new(WorkerBackend::new(spec, command)) as Arc<dyn ModelBackend>)
        })
        .collect()
}

/// The way an application should run engines: nothing an engine does to its process
/// reaches the application. Engines without a command in `commands` are omitted.
pub fn isolated_backends(
    commands: &BTreeMap<ProviderId, WorkerCommand>,
) -> Vec<Arc<dyn ModelBackend>> {
    isolated_backends_for(asr_local::built_in_backend_specs(), commands)
}
