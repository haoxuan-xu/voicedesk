//! Records outgoing system audio into a mono 16-bit PCM WAV file.
//!
//! ```text
//! cargo run -p audio --example record_system_audio -- <seconds> <output.wav> [sample_rate_hz]
//! ```

use std::env;
use std::fs;
use std::io::{Write, stdout};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use audio::{AudioConfig, FrameScorer, NeuralSpeechScorer, SystemAudioSource};
use dictation_api::AudioSource;
use dictation_types::{AppError, AppResult, AudioCaptureConfig, AudioChunk};

const EXAMPLE_CHUNK_MS: u32 = 20;
const LEVEL_EVERY: Duration = Duration::from_millis(200);

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let (Some(seconds), Some(output)) = (
        args.first().and_then(|s| s.parse::<u64>().ok()),
        args.get(1),
    ) else {
        eprintln!("usage: record_system_audio <seconds> <output.wav> [sample_rate_hz]");
        return ExitCode::FAILURE;
    };
    let rate = match args.get(2) {
        Some(raw) => match raw.parse::<u32>() {
            Ok(hz) => Some(hz),
            Err(_) => {
                eprintln!("invalid sample_rate_hz: {raw}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    match run(Duration::from_secs(seconds), Path::new(output), rate) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(length: Duration, output: &Path, sample_rate_hz: Option<u32>) -> AppResult<()> {
    let config = AudioConfig::bundled()?;
    let source = SystemAudioSource::new(config.resampling.clone(), config.capture.clone())?;
    let devices = source.list_devices()?;
    println!("system audio devices:");
    for device in &devices {
        let mark = if device.is_default { "*" } else { " " };
        println!(
            " {mark} {} [{}] ({} Hz, {} channel(s))",
            device.name, device.id, device.sample_rate_hz, device.channels
        );
    }

    let rate = sample_rate_hz.unwrap_or_else(|| NeuralSpeechScorer::new().sample_rate_hz());
    let capture = AudioCaptureConfig::new(rate, EXAMPLE_CHUNK_MS);
    let mut session = source.start_capture(capture)?;
    let level = session.level();
    println!(
        "\nrecording system audio at {rate} Hz mono for {} s...",
        length.as_secs()
    );

    let started = Instant::now();
    let mut samples = Vec::new();
    let mut last_print = Instant::now();
    while started.elapsed() < length && session.is_active() {
        if let Some(chunk) = session.read_chunk(LEVEL_EVERY)? {
            samples.extend_from_slice(&chunk.samples);
        }
        if last_print.elapsed() >= LEVEL_EVERY {
            last_print = Instant::now();
            let value = level.get();
            let bar = "#".repeat((value * 100.0).round() as usize);
            print!(
                "\r{:>5.1} s  level {value:.3} {bar:<60}",
                started.elapsed().as_secs_f32()
            );
            let _ = stdout().flush();
        }
    }
    println!();
    if let Some(reason) = session.interruption() {
        println!("the recording stopped by itself: {reason}");
    }
    let dropouts = session.dropouts();
    samples.extend_from_slice(&session.stop()?.samples);
    let recording = AudioChunk::new(samples, rate, 1);

    let peak = recording
        .samples
        .iter()
        .fold(0.0_f32, |top, sample| top.max(sample.abs()));
    println!(
        "recorded {} ms ({} samples), loudest sample {peak:.4}, glitches reported {dropouts}",
        recording.duration_ms(),
        recording.samples.len()
    );
    if peak == 0.0 {
        println!(
            "everything is silent: either nothing was playing or system audio recording access \
             was refused. Allow it in System Settings > Privacy & Security > Screen & System \
             Audio Recording (System Audio Recording Only) for the app that ran this."
        );
    }

    write_wav(output, &recording)?;
    println!("saved {}", output.display());
    Ok(())
}

/// 16-bit PCM.
fn write_wav(path: &Path, chunk: &AudioChunk) -> AppResult<()> {
    let data_len = (chunk.samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&chunk.channels.to_le_bytes());
    bytes.extend_from_slice(&chunk.sample_rate_hz.to_le_bytes());
    bytes.extend_from_slice(&(chunk.sample_rate_hz * 2 * u32::from(chunk.channels)).to_le_bytes());
    bytes.extend_from_slice(&(2 * chunk.channels).to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in &chunk.samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fs::write(path, bytes).map_err(|err| AppError::storage(format!("{}: {err}", path.display())))
}
