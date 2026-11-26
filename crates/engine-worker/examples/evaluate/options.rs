use std::path::PathBuf;

use dictation_types::{AppError, AppResult, ModelId};
use engine_worker::WorkerCommand;

use crate::support::{take_cut, take_option};

const USAGE: &str = "usage: evaluate [--catalog <file>] [--worker <worker program>] \
     [--tell-language yes|no] [--cut at-pauses] [--gate speech] \
     [--speech-threshold <0 to 1>] [--piece-ms <ms>] [--details <file>] \
     [--summary <file>] <model id> <models folder> <manifest.tsv> [language ...]";

pub enum Command {
    Rescore(PathBuf),
    Run(Box<RunOptions>),
}

pub struct RunOptions {
    pub catalog: Option<PathBuf>,
    pub worker: Option<WorkerCommand>,
    pub tell_language: bool,
    pub at_pauses: bool,
    pub gated: bool,
    pub speech_threshold: Option<f32>,
    pub piece_ms: Option<u64>,
    pub details: Option<PathBuf>,
    pub summary: Option<PathBuf>,
    pub model_id: ModelId,
    pub models_folder: PathBuf,
    pub manifest: PathBuf,
    pub languages: Vec<String>,
}

pub fn parse(mut args: Vec<String>) -> AppResult<Command> {
    if let Some(listing) = take_option(&mut args, "--rescore")? {
        return Ok(Command::Rescore(PathBuf::from(listing)));
    }
    let catalog = take_option(&mut args, "--catalog")?.map(PathBuf::from);
    let worker = take_option(&mut args, "--worker")?.map(WorkerCommand::new);
    let tell_language = match take_option(&mut args, "--tell-language")?.as_deref() {
        None | Some("yes") => true,
        Some("no") => false,
        Some(other) => {
            return Err(AppError::validation(format!(
                "--tell-language takes yes or no, not '{other}'"
            )));
        }
    };
    let at_pauses = take_cut(&mut args)?;
    let gated = match take_option(&mut args, "--gate")?.as_deref() {
        None => false,
        Some("speech") => true,
        Some(other) => {
            return Err(AppError::validation(format!(
                "--gate takes 'speech', not '{other}'"
            )));
        }
    };
    let speech_threshold = take_option(&mut args, "--speech-threshold")?
        .map(|value| {
            value.parse::<f32>().map_err(|_| {
                AppError::validation(format!("--speech-threshold takes a number, not '{value}'"))
            })
        })
        .transpose()?;
    let piece_ms = take_option(&mut args, "--piece-ms")?
        .map(|value| {
            value.parse::<u64>().map_err(|_| {
                AppError::validation(format!("--piece-ms takes milliseconds, not '{value}'"))
            })
        })
        .transpose()?;
    let details = take_option(&mut args, "--details")?.map(PathBuf::from);
    let summary = take_option(&mut args, "--summary")?.map(PathBuf::from);
    if args.len() < 3 {
        return Err(AppError::validation(USAGE));
    }
    let mut positional = args.into_iter();
    let model_id = ModelId::new(positional.next().expect("length checked above"));
    let models_folder = PathBuf::from(positional.next().expect("length checked above"));
    let manifest = PathBuf::from(positional.next().expect("length checked above"));
    let languages = positional.collect();
    Ok(Command::Run(Box::new(RunOptions {
        catalog,
        worker,
        tell_language,
        at_pauses,
        gated,
        speech_threshold,
        piece_ms,
        details,
        summary,
        model_id,
        models_folder,
        manifest,
        languages,
    })))
}
