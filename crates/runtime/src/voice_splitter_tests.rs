#[path = "voice_splitter_tests/cutting.rs"]
mod cutting;
#[path = "voice_splitter_tests/latency.rs"]
mod latency;
#[path = "voice_splitter_tests/latency_profile.rs"]
mod latency_profile;
#[path = "voice_splitter_tests/latency_trace.rs"]
mod latency_trace;
#[path = "voice_splitter_tests/quiet.rs"]
mod quiet;
#[path = "voice_splitter_tests/real.rs"]
mod real;

use std::f32::consts::PI;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use audio::{AudioConfig, loudness};
use dictation_api::{AsrEngine, AsrSession, AudioCaptureSession, AudioSource, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, InputLevel,
    InsertMethod, InsertOutcome, LanguageMixing, Languages, OutputTiming, ProviderId, Transcript,
    TranscriptId, TranscriptSegment,
};
use pipeline::{
    ContinuationTuning, DictationPipeline, DictationRequest, PartialTuning, PipelineDeps,
    SpeechSplitter,
};

use super::VoiceSplitter;
use crate::RuntimeConfig;

pub(super) const SAMPLE_RATE_HZ: u32 = 16_000;

pub(super) fn peak_250ms_rms(samples: &[f32], sample_rate_hz: u32) -> f32 {
    let win = (sample_rate_hz as usize / 4).max(1);
    if samples.len() <= win {
        return loudness(samples);
    }
    let step = (win / 4).max(1);
    let mut max_rms = 0.0f32;
    let mut pos = 0;
    while pos < samples.len() {
        let end = (pos + win).min(samples.len());
        max_rms = max_rms.max(loudness(&samples[pos..end]));
        if end == samples.len() {
            break;
        }
        pos += step;
    }
    max_rms
}

pub(super) fn locate_slice(haystack: &[f32], needle: &[f32]) -> Option<(usize, usize)> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let prefix = needle.len().min(64);
    for start in 0..=haystack.len() - needle.len() {
        if haystack[start..start + prefix] == needle[..prefix]
            && haystack[start..start + needle.len()] == *needle
        {
            return Some((start, start + needle.len()));
        }
    }
    None
}

pub(super) fn synthetic_ambient_noise(seed: u64, frames: usize, target_rms: f32) -> Vec<f32> {
    let mut state = seed;
    let mut out = vec![0.0f32; frames];
    let mut y1 = 0.0f32;
    let mut y2 = 0.0f32;
    for (i, slot) in out.iter_mut().enumerate() {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let w = (((state >> 33) as f32) / (u32::MAX as f32 / 2.0)) * 2.0 - 1.0;
        y1 = 0.94 * y1 + 0.06 * w;
        y2 = 0.80 * y2 + 0.20 * y1;
        let t = i as f32 / SAMPLE_RATE_HZ as f32;
        let hum = 0.12 * (2.0 * PI * 60.0 * t).sin() + 0.08 * (2.0 * PI * 120.0 * t).sin();
        *slot = y2 + 0.15 * w + 0.2 * hum;
    }
    let current = loudness(&out);
    if current > 0.0 {
        let gain = target_rms / current;
        for sample in &mut out {
            *sample = (*sample * gain).clamp(-1.0, 1.0);
        }
    }
    out
}

pub(super) fn synthetic_speech(frames: usize, target_rms: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; frames];
    let mut phase = 0.0f32;
    for (i, slot) in out.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE_HZ as f32;
        let f0 = 135.0 + 25.0 * (2.0 * PI * 1.3 * t).sin();
        phase += f0 / SAMPLE_RATE_HZ as f32;
        if phase >= 1.0 {
            phase -= 1.0;
        }
        let envelope = 0.5 - 0.5 * (2.0 * PI * 3.5 * t).cos();
        let f1 = 550.0 + 150.0 * (2.0 * PI * 0.9 * t).sin();
        let f2 = 1_400.0 + 350.0 * (2.0 * PI * 1.1 * t).cos();
        let f3 = 2_500.0;
        let mut val = 0.0f32;
        for harmonic in 1..=28 {
            let freq = f0 * harmonic as f32;
            let w1 = (-((freq - f1) / 140.0).powi(2)).exp();
            let w2 = 0.7 * (-((freq - f2) / 220.0).powi(2)).exp();
            let w3 = 0.35 * (-((freq - f3) / 300.0).powi(2)).exp();
            val += ((w1 + w2 + w3) / (1.0 + 0.04 * harmonic as f32))
                * (2.0 * PI * phase * harmonic as f32).sin();
        }
        *slot = val * envelope;
    }
    let current = loudness(&out);
    if current > 0.0 {
        let gain = target_rms / current;
        for sample in &mut out {
            *sample = (*sample * gain).clamp(-1.0, 1.0);
        }
    }
    out
}

pub(super) struct PacedAudioSource {
    pub(super) samples: Arc<Vec<f32>>,
    pub(super) sample_rate_hz: u32,
    pub(super) chunk_frames: usize,
    pub(super) chunk_interval: Duration,
    pub(super) done: Arc<Mutex<bool>>,
}

struct PacedAudioSession {
    samples: Arc<Vec<f32>>,
    sample_rate_hz: u32,
    chunk_frames: usize,
    chunk_interval: Duration,
    cursor: usize,
    next_emit: Instant,
    active: bool,
    done: Arc<Mutex<bool>>,
}

impl AudioSource for PacedAudioSource {
    fn list_devices(&self) -> AppResult<Vec<dictation_types::AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(PacedAudioSession {
            samples: Arc::clone(&self.samples),
            sample_rate_hz: self.sample_rate_hz,
            chunk_frames: self.chunk_frames,
            chunk_interval: self.chunk_interval,
            cursor: 0,
            next_emit: Instant::now(),
            active: true,
            done: Arc::clone(&self.done),
        }))
    }
}

impl AudioCaptureSession for PacedAudioSession {
    fn read_chunk(&mut self, timeout: Duration) -> AppResult<Option<AudioChunk>> {
        if !self.active {
            return Ok(None);
        }
        if self.cursor >= self.samples.len() {
            *self.done.lock().unwrap() = true;
            thread::sleep(timeout.min(Duration::from_millis(5)));
            return Ok(None);
        }
        if !self.chunk_interval.is_zero() {
            let now = Instant::now();
            if self.next_emit > now {
                let wait = (self.next_emit - now).min(timeout);
                thread::sleep(wait);
                if Instant::now() < self.next_emit {
                    return Ok(None);
                }
            }
            self.next_emit += self.chunk_interval;
        }
        let end = (self.cursor + self.chunk_frames).min(self.samples.len());
        let piece = self.samples[self.cursor..end].to_vec();
        self.cursor = end;
        if self.cursor >= self.samples.len() {
            *self.done.lock().unwrap() = true;
        }
        Ok(Some(AudioChunk::new(piece, self.sample_rate_hz, 1)))
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        self.active = false;
        let rest = if self.cursor < self.samples.len() {
            let slice = self.samples[self.cursor..].to_vec();
            self.cursor = self.samples.len();
            slice
        } else {
            Vec::new()
        };
        Ok(AudioChunk::new(rest, self.sample_rate_hz, 1))
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.active = false;
        Ok(())
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn interruption(&self) -> Option<AppError> {
        None
    }

    fn dropouts(&self) -> u32 {
        0
    }

    fn level(&self) -> InputLevel {
        InputLevel::new()
    }
}

#[derive(Debug, Clone)]
pub(super) struct RecordedCall {
    pub(super) index: usize,
    pub(super) frames: usize,
    pub(super) range: Option<(usize, usize)>,
    pub(super) rms: f32,
    pub(super) peak_window_rms: f32,
    pub(super) text: String,
}

pub(super) struct InspectingAsrEngine {
    pub(super) inner: Arc<dyn AsrEngine>,
    pub(super) full_audio: Arc<Vec<f32>>,
    pub(super) sample_rate_hz: u32,
    pub(super) calls: Arc<Mutex<Vec<RecordedCall>>>,
}

impl AsrEngine for InspectingAsrEngine {
    fn id(&self) -> ProviderId {
        self.inner.id()
    }

    fn capabilities(&self) -> AsrCaps {
        self.inner.capabilities()
    }

    fn interrupt(&self) {
        self.inner.interrupt();
    }

    fn start(&self, opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        self.inner.start(opts)
    }

    fn transcribe(&self, audio: &[f32], options: AsrOptions) -> AppResult<Transcript> {
        let transcript = self.inner.transcribe(audio, options)?;
        let mut calls = self.calls.lock().unwrap();
        let index = calls.len();
        calls.push(RecordedCall {
            index,
            frames: audio.len(),
            range: locate_slice(&self.full_audio, audio),
            rms: loudness(audio),
            peak_window_rms: peak_250ms_rms(audio, self.sample_rate_hz),
            text: transcript.raw_text.clone(),
        });
        Ok(transcript)
    }
}

pub(super) struct RecordingInjector;

impl TextInjector for RecordingInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(method))
    }
}

struct StubAsrEngine;

impl AsrEngine for StubAsrEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("stub-vad-test")
    }

    fn capabilities(&self) -> AsrCaps {
        AsrCaps {
            supports_streaming: false,
            supports_batch: true,
            max_duration_secs: Some(30),
            supports_hotwords: false,
            supported_languages: Vec::new(),
            language_mixing: LanguageMixing::OnePerUtterance,
            supports_per_segment_language: false,
            operates_locally: true,
            sample_rate_hz: SAMPLE_RATE_HZ,
        }
    }

    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Err(AppError::unsupported("streaming not used"))
    }

    fn transcribe(&self, audio: &[f32], opts: AsrOptions) -> AppResult<Transcript> {
        let mut transcript = Transcript::new(TranscriptId::new("stub"), "ok", opts.languages);
        let end_ms = (audio.len() as u64 * 1_000) / u64::from(SAMPLE_RATE_HZ);
        transcript.segments = vec![TranscriptSegment::new("ok", 0, end_ms)?];
        Ok(transcript)
    }
}

fn run_pipeline_with_stub(
    splitter: Arc<VoiceSplitter>,
    runtime_config: &RuntimeConfig,
    samples: Vec<f32>,
) -> (Vec<RecordedCall>, String) {
    let samples_arc = Arc::new(samples);
    let done = Arc::new(Mutex::new(false));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let chunk_frames =
        (u64::from(runtime_config.capture_chunk_ms) * u64::from(SAMPLE_RATE_HZ) / 1_000) as usize;
    let source = Arc::new(PacedAudioSource {
        samples: Arc::clone(&samples_arc),
        sample_rate_hz: SAMPLE_RATE_HZ,
        chunk_frames,
        chunk_interval: Duration::ZERO,
        done: Arc::clone(&done),
    });
    let engine = Arc::new(InspectingAsrEngine {
        inner: Arc::new(StubAsrEngine),
        full_audio: Arc::clone(&samples_arc),
        sample_rate_hz: SAMPLE_RATE_HZ,
        calls: Arc::clone(&calls),
    });
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: source,
        splitter: splitter as Arc<dyn SpeechSplitter>,
        engine,
        injector: Arc::new(RecordingInjector),
        llm: None,
    });
    let request = DictationRequest {
        capture: AudioCaptureConfig {
            device_id: None,
            sample_rate_hz: SAMPLE_RATE_HZ,
            frame_duration_ms: runtime_config.capture_chunk_ms,
            fall_back_to_default: true,
        },
        recognition: AsrOptions::new(Languages::parse("en").unwrap()),
        insert_method: InsertMethod::CopyOnly,
        output: OutputTiming::AtTheEnd,
        pause_check_ms: runtime_config.pause_check_ms,
        partial: PartialTuning {
            min_interval_ms: 100,
            poll_interval_ms: 50,
            ahead_interval_ms: 750,
        },
        continuation: ContinuationTuning { space_window_ms: 0 },
        fillers: None,
        chinese_script: None,
        terms: Vec::new(),
        correction: None,
        mode: None,
        keep_audio: false,
    };
    pipeline.start(request).expect("start pipeline");
    while !*done.lock().unwrap() {
        thread::sleep(Duration::from_millis(5));
    }
    thread::sleep(Duration::from_millis(20));
    let outcome = pipeline.finish().expect("finish pipeline");
    let recorded = calls.lock().unwrap().clone();
    (recorded, outcome.transcript.raw_text)
}

#[test]
fn recorder_and_voice_splitter_do_not_send_synthetic_ambient_noise_to_asr() {
    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let splitter = Arc::new(
        VoiceSplitter::new(audio_config, Some(20), runtime_config.cutting())
            .expect("build VoiceSplitter"),
    );

    let noise_only = synthetic_ambient_noise(5, 3 * SAMPLE_RATE_HZ as usize, 0.0015);
    let (noise_calls, noise_text) =
        run_pipeline_with_stub(Arc::clone(&splitter), &runtime_config, noise_only);
    assert!(
        noise_calls.is_empty(),
        "pure ambient noise triggered ASR calls: {noise_calls:?}"
    );
    assert!(
        noise_text.is_empty(),
        "pure ambient noise produced transcript: {noise_text:?}"
    );

    let ref_rms = 0.1f32;
    let ref_speech = synthetic_speech((SAMPLE_RATE_HZ as usize * 3) / 2, ref_rms);
    let speech_bg = synthetic_ambient_noise(13, ref_speech.len(), 0.0012);
    let leading_noise = synthetic_ambient_noise(7, 2 * SAMPLE_RATE_HZ as usize, 0.0012);
    let trailing_noise = synthetic_ambient_noise(19, SAMPLE_RATE_HZ as usize, 0.0012);

    let tail = &trailing_noise[trailing_noise.len() - (SAMPLE_RATE_HZ as usize / 2)..];
    let tail_pieces = splitter
        .split(&AudioChunk::new(tail.to_vec(), SAMPLE_RATE_HZ, 1))
        .expect("split trailing noise");
    assert!(
        tail_pieces.is_empty(),
        "trailing 500ms pure noise leaked through VoiceSplitter::split"
    );

    for speech_rms in [0.05f32, 0.012] {
        let scale = speech_rms / ref_rms;
        let mut samples = leading_noise.clone();
        samples.extend(
            ref_speech
                .iter()
                .zip(speech_bg.iter())
                .map(|(&s, &n)| (s * scale + n).clamp(-1.0, 1.0)),
        );
        samples.extend_from_slice(&trailing_noise);

        let (recorded, raw_text) =
            run_pipeline_with_stub(Arc::clone(&splitter), &runtime_config, samples);
        assert!(
            !recorded.is_empty(),
            "speech_rms={speech_rms}: speech segment was dropped"
        );
        assert!(
            !raw_text.is_empty(),
            "speech_rms={speech_rms}: pipeline produced empty transcript"
        );
        for call in &recorded {
            assert!(
                call.peak_window_rms >= 0.005,
                "speech_rms={speech_rms}: pure noise call sent to ASR: {call:?}"
            );
        }
    }
}
