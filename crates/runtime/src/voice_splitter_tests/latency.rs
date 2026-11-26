use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asr_local::LocalAsrEngine;
use audio::AudioConfig;
use dictation_api::AsrEngine;
use dictation_types::{
    AsrOptions, AudioCaptureConfig, InsertMethod, Languages, ModelId, OutputTiming,
};
use pipeline::{
    DictationPipeline, DictationRequest, FillerLists, PipelineConfig, PipelineDeps, SpeechSplitter,
};
use serde::Serialize;
use text::TextConfig;

use super::super::VoiceSplitter;
use super::latency_profile::{build_real_engine, collect_wav_paths, median};
use super::latency_trace::{
    AsrCallRecord, DoneSignal, RealtimeAudioSource, RunReport, TraceStore, TracingAsrEngine,
    TracingInjector, TracingSplitter, locate_by_fingerprint, record_pipeline_event,
};
use super::quiet::{read_wav_mono, require_env};
use crate::RuntimeConfig;

pub(super) const ENV_MODEL_ID: &str = "VOICEDECK_LAT_MODEL_ID";
pub(super) const ENV_MODELS_DIR: &str = "VOICEDECK_LAT_MODELS_DIR";
pub(super) const ENV_WAVS: &str = "VOICEDECK_LAT_WAVS";
pub(super) const ENV_LANGUAGES: &str = "VOICEDECK_LAT_LANGUAGES";
const ENV_OUTPUT: &str = "VOICEDECK_LAT_OUTPUT";
const ENV_RUNS: &str = "VOICEDECK_LAT_RUNS";
const ENV_JSON_OUT: &str = "VOICEDECK_LAT_JSON_OUT";
pub(super) const ENV_WORKER_BIN: &str = "VOICEDECK_LAT_WORKER_BIN";

fn signed_ms(from: Instant, to: Instant) -> f64 {
    if to >= from {
        to.duration_since(from).as_secs_f64() * 1_000.0
    } else {
        -(from.duration_since(to).as_secs_f64() * 1_000.0)
    }
}

fn build_fillers() -> FillerLists {
    let text_config = TextConfig::bundled().expect("bundled text config");
    FillerLists {
        universal: text_config.universal_fillers,
        words: text_config.fillers,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_one(
    file: &str,
    samples: &[f32],
    sample_rate_hz: u32,
    engine: &Arc<LocalAsrEngine>,
    audio_config: &AudioConfig,
    runtime_config: &RuntimeConfig,
    pipeline_config: &PipelineConfig,
    fillers: &FillerLists,
    languages: &Languages,
    output: OutputTiming,
    run_index: usize,
) -> RunReport {
    let max_secs = engine.capabilities().max_duration_secs;
    let voice_splitter = Arc::new(
        VoiceSplitter::new(audio_config.clone(), max_secs, runtime_config.cutting())
            .expect("build VoiceSplitter"),
    );
    let trace = Arc::new(Mutex::new(TraceStore::default()));
    let done = Arc::new(DoneSignal::new());
    let samples_arc = Arc::new(samples.to_vec());
    let chunk_frames =
        (u64::from(runtime_config.capture_chunk_ms) * u64::from(sample_rate_hz) / 1_000) as usize;
    let source = Arc::new(RealtimeAudioSource {
        samples: Arc::clone(&samples_arc),
        sample_rate_hz,
        chunk_frames,
        chunk_interval: Duration::from_millis(u64::from(runtime_config.capture_chunk_ms)),
        done: Arc::clone(&done),
        trace: Arc::clone(&trace),
    });
    let splitter = Arc::new(TracingSplitter {
        inner: voice_splitter as Arc<dyn SpeechSplitter>,
        trace: Arc::clone(&trace),
    });
    let tracing_engine = Arc::new(TracingAsrEngine {
        inner: Arc::clone(engine) as Arc<dyn AsrEngine>,
        trace: Arc::clone(&trace),
    });
    let injector = Arc::new(TracingInjector {
        trace: Arc::clone(&trace),
    });
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: source,
        splitter,
        engine: tracing_engine,
        injector,
        llm: None,
    });
    let listener_trace = Arc::clone(&trace);
    pipeline.set_listener(Arc::new(move |event| {
        record_pipeline_event(&listener_trace, event);
    }));

    let mut recognition = AsrOptions::new(languages.clone());
    recognition.streaming = engine.capabilities().supports_streaming;
    let request = DictationRequest {
        capture: AudioCaptureConfig {
            device_id: None,
            sample_rate_hz,
            frame_duration_ms: runtime_config.capture_chunk_ms,
            fall_back_to_default: true,
        },
        recognition,
        insert_method: InsertMethod::PasteWithClipboardRestore,
        output,
        pause_check_ms: runtime_config.pause_check_ms,
        partial: pipeline_config.partial.clone(),
        continuation: pipeline_config.continuation.clone(),
        fillers: Some(fillers.clone()),
        chinese_script: None,
        terms: Vec::new(),
        correction: None,
        mode: None,
        keep_audio: true,
    };

    pipeline.start(request).expect("start pipeline");
    done.wait();
    let t_stop = Instant::now();
    let outcome = pipeline.finish().expect("finish pipeline");
    let t_done = Instant::now();

    let store = trace.lock().unwrap();
    let rec_thread = store
        .recorder_thread
        .expect("recorder thread should have run");
    let t_rec_stopped = store
        .session_stop_exit
        .expect("audio session stop should have been called");
    let t_capture_started = store
        .capture_started
        .expect("capture start should be recorded");

    let rec_splits: Vec<_> = store
        .splits
        .iter()
        .filter(|call| call.thread != rec_thread)
        .collect();
    let rest_split = *rec_splits
        .last()
        .expect("recognizer thread must invoke splitter.split for Job::Rest");
    let t_rest_vad_start = rest_split.enter;
    let t_rest_vad_end = rest_split.exit;

    let mut split_idx = 0usize;
    let mut pending_from_split: Option<(&'static str, usize, usize)> = None;
    let mut asr_calls = Vec::with_capacity(store.asr_calls.len());
    let mut pre_stop_asr_calls = 0usize;
    let mut queued_crossing_asr_calls = 0usize;
    let mut rest_asr_calls = 0usize;
    let mut t_rest_asr_end = t_rest_vad_end;

    for (index, call) in store.asr_calls.iter().enumerate() {
        while split_idx < rec_splits.len() && rec_splits[split_idx].exit <= call.enter {
            let sp = rec_splits[split_idx];
            let kind = if split_idx + 1 == rec_splits.len() {
                "rest"
            } else {
                "ahead"
            };
            if let Some(&first_len) = sp.piece_frames.first() {
                pending_from_split = Some((kind, first_len, sp.piece_frames.len()));
            }
            split_idx += 1;
        }
        let job_kind = match pending_from_split {
            Some((kind, expected_frames, remaining))
                if remaining > 0 && expected_frames == call.frames =>
            {
                pending_from_split =
                    (remaining > 1).then_some((kind, expected_frames, remaining - 1));
                kind
            }
            _ => {
                pending_from_split = None;
                "piece"
            }
        };
        let phase = if call.enter >= t_rest_vad_end {
            rest_asr_calls += 1;
            if call.exit > t_rest_asr_end {
                t_rest_asr_end = call.exit;
            }
            "rest"
        } else if call.exit > t_stop {
            queued_crossing_asr_calls += 1;
            "queued_or_inflight"
        } else {
            pre_stop_asr_calls += 1;
            "pre_stop"
        };
        let range_secs = locate_by_fingerprint(samples, call.frames, &call.prefix, &call.suffix)
            .map(|(s, e)| {
                (
                    s as f64 / f64::from(sample_rate_hz),
                    e as f64 / f64::from(sample_rate_hz),
                )
            });
        asr_calls.push(AsrCallRecord {
            index,
            job_kind,
            phase,
            start_rel_stop_ms: signed_ms(t_stop, call.enter),
            end_rel_stop_ms: signed_ms(t_stop, call.exit),
            duration_ms: signed_ms(call.enter, call.exit),
            engine_asr_ms: call.engine_asr_ms,
            audio_ms: call.frames as f64 * 1_000.0 / f64::from(sample_rate_hz),
            range_secs,
            model_load_ms: call.model_load_ms,
            text: call.text.clone(),
        });
    }

    let mut recorder_vad_calls = 0usize;
    let mut recorder_vad_total_ms = 0.0f64;
    let mut recorder_vad_max_ms = 0.0f64;
    let mut cuts_triggered = 0usize;
    for call in &store.finished_until {
        let ms = signed_ms(call.enter, call.exit);
        recorder_vad_calls += 1;
        recorder_vad_total_ms += ms;
        recorder_vad_max_ms = recorder_vad_max_ms.max(ms);
        if call.cut_at.is_some() {
            cuts_triggered += 1;
        }
    }
    for call in store.splits.iter().filter(|c| c.thread == rec_thread) {
        let ms = signed_ms(call.enter, call.exit);
        recorder_vad_calls += 1;
        recorder_vad_total_ms += ms;
        recorder_vad_max_ms = recorder_vad_max_ms.max(ms);
    }
    let ahead_splits = store
        .splits
        .iter()
        .filter(|c| c.thread != rec_thread)
        .count()
        .saturating_sub(1);

    let pre_stop_screen_chars = store
        .injections
        .iter()
        .rev()
        .find(|ev| ev.at <= t_stop)
        .map_or(0, |ev| ev.screen_chars);
    let first_screen_secs = store
        .injections
        .iter()
        .find(|ev| ev.screen_chars > 0)
        .map(|ev| signed_ms(t_capture_started, ev.at) / 1_000.0);

    let rest_input_range_secs = locate_by_fingerprint(
        samples,
        rest_split.input_frames,
        &rest_split.prefix,
        &rest_split.suffix,
    )
    .map(|(s, e)| {
        (
            s as f64 / f64::from(sample_rate_hz),
            e as f64 / f64::from(sample_rate_hz),
        )
    });
    let rest_pieces_ms = rest_split
        .piece_frames
        .iter()
        .map(|frames| *frames as f64 * 1_000.0 / f64::from(sample_rate_hz))
        .collect();

    let final_text = outcome.transcript.effective_text().to_owned();
    let final_text_chars = final_text.chars().count();
    let screen_matches_final = store.screen_text == final_text;

    RunReport {
        file: file.to_owned(),
        duration_secs: samples.len() as f64 / f64::from(sample_rate_hz),
        languages: languages.to_string(),
        output_timing: output.as_str().to_owned(),
        run_index,
        stop_recorder_ms: signed_ms(t_stop, t_rec_stopped),
        wait_queued_ms: signed_ms(t_rec_stopped, t_rest_vad_start),
        rest_vad_ms: signed_ms(t_rest_vad_start, t_rest_vad_end),
        rest_asr_ms: signed_ms(t_rest_vad_end, t_rest_asr_end),
        clean_ms: signed_ms(t_rest_asr_end, t_done),
        total_ms: signed_ms(t_stop, t_done),
        rest_input_ms: rest_split.input_frames as f64 * 1_000.0 / f64::from(sample_rate_hz),
        rest_input_range_secs,
        rest_pieces_ms,
        cuts_triggered,
        ahead_splits,
        total_asr_calls: store.asr_calls.len(),
        pre_stop_asr_calls,
        queued_crossing_asr_calls,
        rest_asr_calls,
        recorder_vad_calls,
        recorder_vad_total_ms,
        recorder_vad_max_ms,
        partial_events: store.partial_events,
        inject_events: store.injections.len(),
        pre_stop_screen_chars,
        first_screen_secs,
        final_text_chars,
        screen_matches_final,
        final_text,
        asr_calls,
    }
}

#[derive(Serialize)]
struct SuiteOutput {
    model_id: String,
    worker_isolated: bool,
    model_load_ms: f64,
    languages: String,
    output_timing: String,
    runs_per_file: usize,
    runs: Vec<RunReport>,
}

#[test]
#[ignore = "requires local ASR model and real WAV recordings (set VOICEDECK_LAT_MODEL_ID, VOICEDECK_LAT_MODELS_DIR, VOICEDECK_LAT_WAVS, VOICEDECK_LAT_LANGUAGES, VOICEDECK_LAT_OUTPUT, VOICEDECK_LAT_RUNS; optional VOICEDECK_LAT_WORKER_BIN, VOICEDECK_LAT_JSON_OUT)"]
fn real_recordings_measure_stop_to_text_latency() {
    let model_id = ModelId::new(require_env(ENV_MODEL_ID));
    let models_dir = PathBuf::from(require_env(ENV_MODELS_DIR));
    let wav_paths = collect_wav_paths(&require_env(ENV_WAVS));
    let languages = Languages::parse(&require_env(ENV_LANGUAGES))
        .unwrap_or_else(|err| panic!("invalid {ENV_LANGUAGES}: {err}"));
    let output: OutputTiming = require_env(ENV_OUTPUT)
        .parse()
        .unwrap_or_else(|err| panic!("invalid {ENV_OUTPUT}: {err}"));
    let runs_per_file: usize = require_env(ENV_RUNS)
        .parse()
        .unwrap_or_else(|err| panic!("invalid {ENV_RUNS}: {err}"));
    assert!(runs_per_file >= 1, "{ENV_RUNS} must be >= 1");
    let worker_bin = env::var(ENV_WORKER_BIN)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let json_out = env::var(ENV_JSON_OUT)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let (engine, load_ms) = build_real_engine(&model_id, models_dir, worker_bin.clone());
    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let pipeline_config = PipelineConfig::bundled().expect("bundled pipeline config");
    let fillers = build_fillers();

    eprintln!(
        "=== Dictation Latency Benchmark: model={model_id}, worker={}, load_ms={load_ms:.1}, lang={languages}, output={}, runs={runs_per_file} ===",
        worker_bin.is_some(),
        output.as_str()
    );

    let mut all_runs = Vec::new();
    for wav_path in &wav_paths {
        let name = wav_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");
        let (samples, sample_rate_hz) = read_wav_mono(wav_path);
        let mut file_runs = Vec::with_capacity(runs_per_file);
        for run_idx in 0..runs_per_file {
            let report = run_one(
                name,
                &samples,
                sample_rate_hz,
                &engine,
                &audio_config,
                &runtime_config,
                &pipeline_config,
                &fillers,
                &languages,
                output,
                run_idx + 1,
            );
            assert!(
                report.screen_matches_final,
                "{name} run {}: fake injector screen text did not match final_text",
                run_idx + 1
            );
            eprintln!(
                "  {name} [run {}/{runs_per_file}] total={:.1}ms (rec={:.1} wait={:.1} vad={:.1} asr={:.1} clean={:.1}) rest_in={:.0}ms calls={} pre_chars={}/{}",
                run_idx + 1,
                report.total_ms,
                report.stop_recorder_ms,
                report.wait_queued_ms,
                report.rest_vad_ms,
                report.rest_asr_ms,
                report.clean_ms,
                report.rest_input_ms,
                report.total_asr_calls,
                report.pre_stop_screen_chars,
                report.final_text_chars,
            );
            file_runs.push(report);
        }
        let totals: Vec<f64> = file_runs.iter().map(|r| r.total_ms).collect();
        let waits: Vec<f64> = file_runs.iter().map(|r| r.wait_queued_ms).collect();
        let vads: Vec<f64> = file_runs.iter().map(|r| r.rest_vad_ms).collect();
        let asrs: Vec<f64> = file_runs.iter().map(|r| r.rest_asr_ms).collect();
        let cleans: Vec<f64> = file_runs.iter().map(|r| r.clean_ms).collect();
        eprintln!(
            "  MEDIAN {name} ({:.2}s): total={:.1}ms | wait={:.1}ms | vad={:.1}ms | asr={:.1}ms | clean={:.1}ms",
            file_runs[0].duration_secs,
            median(&totals),
            median(&waits),
            median(&vads),
            median(&asrs),
            median(&cleans),
        );
        all_runs.extend(file_runs);
    }

    if let Some(path) = json_out {
        let suite = SuiteOutput {
            model_id: model_id.to_string(),
            worker_isolated: worker_bin.is_some(),
            model_load_ms: load_ms,
            languages: languages.to_string(),
            output_timing: output.as_str().to_owned(),
            runs_per_file,
            runs: all_runs,
        };
        let payload = serde_json::to_string_pretty(&suite).expect("serialize suite");
        fs::write(&path, payload)
            .unwrap_or_else(|err| panic!("failed to write '{}': {err}", path.display()));
        eprintln!("Wrote JSON results to {}", path.display());
    }
}
