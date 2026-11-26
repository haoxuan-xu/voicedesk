use std::path::Path;

use audio::AudioConfig;
use dictation_types::{AudioChunk, ModelId};
use model_store::ModelCatalog;
use pipeline::SpeechSplitter;

use super::super::VoiceSplitter;
use super::{SAMPLE_RATE_HZ, synthetic_ambient_noise, synthetic_speech};
use crate::RuntimeConfig;

#[test]
fn voice_splitter_cuts_natural_400ms_pause_between_clauses() {
    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let splitter = VoiceSplitter::new(audio_config, Some(20), runtime_config.cutting())
        .expect("build VoiceSplitter");

    let speech_a = (42 * SAMPLE_RATE_HZ as usize) / 10;
    let pause_len = (4 * SAMPLE_RATE_HZ as usize) / 10;
    let speech_b = SAMPLE_RATE_HZ as usize;
    let pause_start = speech_a;
    let pause_end = speech_a + pause_len;

    let mut samples = synthetic_speech(speech_a, 0.08);
    samples.extend(synthetic_ambient_noise(41, pause_len, 0.0012));
    samples.extend(synthetic_speech(speech_b, 0.08));

    let chunk = AudioChunk::new(samples, SAMPLE_RATE_HZ, 1);
    let cut = splitter
        .finished_until(&chunk)
        .expect("finished_until")
        .expect("400 ms inter-clause pause must trigger a cut");
    assert!(
        cut >= pause_start && cut <= pause_end + (SAMPLE_RATE_HZ as usize / 5),
        "expected cut near 400 ms pause ({pause_start}..={pause_end}), got {cut}"
    );
}

#[test]
fn voice_splitter_soft_cuts_unbroken_speech_at_quietest_dip_before_max_secs() {
    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let splitter = VoiceSplitter::new(audio_config, Some(20), runtime_config.cutting())
        .expect("build VoiceSplitter");

    let total = (85 * SAMPLE_RATE_HZ as usize) / 10;
    let dip_start = (52 * SAMPLE_RATE_HZ as usize) / 10;
    let dip_end = (535 * SAMPLE_RATE_HZ as usize) / 100;
    let mut samples = synthetic_speech(total, 0.08);
    let dip = synthetic_ambient_noise(73, dip_end - dip_start, 0.002);
    samples[dip_start..dip_end].copy_from_slice(&dip);

    let chunk = AudioChunk::new(samples, SAMPLE_RATE_HZ, 1);
    let cut = splitter
        .finished_until(&chunk)
        .expect("finished_until")
        .expect("8.5 s unbroken speech must trigger a soft cut before max_secs");
    let margin = SAMPLE_RATE_HZ as usize / 10;
    assert!(
        cut >= dip_start.saturating_sub(margin) && cut <= dip_end + margin,
        "expected soft cut near quiet dip ({dip_start}..={dip_end}), got {cut}"
    );
}

#[test]
fn shipped_qwen3_asr_06b_caps_max_audio_secs_at_20_to_avoid_token_truncation() {
    let catalog_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    let catalog = ModelCatalog::load(&catalog_path).expect("shipped catalog loads");
    let model = catalog
        .get(&ModelId::new("qwen3-asr-0.6b-int8"))
        .expect("qwen3-asr-0.6b-int8 present in shipped catalog");
    let setting = |key: &str| {
        model
            .engine_settings
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(
        setting("maxAudioSecs"),
        Some("20"),
        "qwen3-asr-0.6b-int8 maxAudioSecs must be 20 to avoid 256-token truncation at 30 s"
    );
    assert_eq!(
        setting("maxNewTokens"),
        Some("256"),
        "maxNewTokens must stay at 256"
    );
}

#[test]
fn voice_splitter_incremental_cutting_triggers_pause_cut_and_resets_cleanly() {
    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let splitter = VoiceSplitter::new(audio_config, Some(20), runtime_config.cutting())
        .expect("build VoiceSplitter");

    let speech_a = 4 * SAMPLE_RATE_HZ as usize;
    let pause_len = (45 * SAMPLE_RATE_HZ as usize) / 100;
    let mut recording = synthetic_speech(speech_a, 0.08);
    recording.extend(synthetic_ambient_noise(51, pause_len, 0.0012));
    recording.extend(synthetic_speech(speech_a, 0.08));
    recording.extend(synthetic_ambient_noise(53, pause_len, 0.0012));

    let step =
        (u64::from(runtime_config.pause_check_ms) * u64::from(SAMPLE_RATE_HZ) / 1_000) as usize;
    let mut pending = Vec::new();
    let mut cuts = 0usize;
    for chunk in recording.chunks(step) {
        pending.extend_from_slice(chunk);
        let heard = AudioChunk::new(pending.clone(), SAMPLE_RATE_HZ, 1);
        if let Some(at) = splitter.finished_until(&heard).expect("finished_until") {
            let at = at.min(pending.len());
            let finished = AudioChunk::new(pending[..at].to_vec(), SAMPLE_RATE_HZ, 1);
            if !splitter.split(&finished).expect("split").is_empty() {
                cuts += 1;
            }
            pending = pending[at..].to_vec();
        }
    }
    assert_eq!(
        cuts, 2,
        "two 4.0 s utterances separated by 450 ms pauses must produce 2 speech cuts"
    );
}

#[test]
fn voice_splitter_refuses_pause_cut_shorter_than_cut_after_ms() {
    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let cut_after_frames =
        (u64::from(runtime_config.cut_after_ms) * u64::from(SAMPLE_RATE_HZ) / 1_000) as usize;
    let splitter = VoiceSplitter::new(audio_config, Some(20), runtime_config.cutting())
        .expect("build VoiceSplitter");

    let speech_a = (12 * SAMPLE_RATE_HZ as usize) / 10;
    let pause_len = (45 * SAMPLE_RATE_HZ as usize) / 100;
    let speech_b = (28 * SAMPLE_RATE_HZ as usize) / 10;
    let mut samples = synthetic_speech(speech_a, 0.08);
    samples.extend(synthetic_ambient_noise(61, pause_len, 0.0012));
    samples.extend(synthetic_speech(speech_b, 0.08));

    let before_end = AudioChunk::new(samples.clone(), SAMPLE_RATE_HZ, 1);
    assert_eq!(
        splitter
            .finished_until(&before_end)
            .expect("finished_until"),
        None,
        "inter-span pause earlier than cutAfterMs must not cut a short fragment"
    );

    samples.extend(synthetic_ambient_noise(62, pause_len, 0.0012));
    let after_end = AudioChunk::new(samples, SAMPLE_RATE_HZ, 1);
    let cut = splitter
        .finished_until(&after_end)
        .expect("finished_until")
        .expect("combined utterance ending past cutAfterMs must cut");
    assert!(
        cut >= cut_after_frames,
        "cut {cut} must be at least cutAfterMs ({cut_after_frames} frames)"
    );
}

#[test]
fn voice_splitter_refuses_trailing_pause_cut_shorter_than_cut_after_ms() {
    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let splitter = VoiceSplitter::new(audio_config, Some(20), runtime_config.cutting())
        .expect("build VoiceSplitter");

    let mut samples = synthetic_speech((15 * SAMPLE_RATE_HZ as usize) / 10, 0.08);
    samples.extend(synthetic_ambient_noise(
        63,
        (23 * SAMPLE_RATE_HZ as usize) / 10,
        0.0012,
    ));
    let chunk = AudioChunk::new(samples, SAMPLE_RATE_HZ, 1);
    assert_eq!(
        splitter.finished_until(&chunk).expect("finished_until"),
        None,
        "trailing pause cut before cutAfterMs must not hand over a short piece"
    );
}

#[test]
fn voice_splitter_soft_cut_ignores_quieter_dip_before_cut_after_ms() {
    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let cut_after_frames =
        (u64::from(runtime_config.cut_after_ms) * u64::from(SAMPLE_RATE_HZ) / 1_000) as usize;
    let splitter = VoiceSplitter::new(audio_config, Some(20), runtime_config.cutting())
        .expect("build VoiceSplitter");

    let total = 8 * SAMPLE_RATE_HZ as usize;
    let early_dip = (15 * SAMPLE_RATE_HZ as usize) / 10;
    let late_dip = (55 * SAMPLE_RATE_HZ as usize) / 10;
    let dip_len = (14 * SAMPLE_RATE_HZ as usize) / 100;
    let mut samples = synthetic_speech(total, 0.08);
    samples[early_dip..early_dip + dip_len].fill(0.0);
    let late = synthetic_ambient_noise(64, dip_len, 0.002);
    samples[late_dip..late_dip + dip_len].copy_from_slice(&late);

    let chunk = AudioChunk::new(samples, SAMPLE_RATE_HZ, 1);
    let cut = splitter
        .finished_until(&chunk)
        .expect("finished_until")
        .expect("8.0 s unbroken speech must soft-cut");
    assert!(
        cut >= cut_after_frames,
        "soft cut {cut} must be at least cutAfterMs ({cut_after_frames} frames)"
    );
    let margin = SAMPLE_RATE_HZ as usize / 10;
    assert!(
        cut >= late_dip.saturating_sub(margin) && cut <= late_dip + dip_len + margin,
        "expected soft cut near late dip ({late_dip}..={}), got {cut}",
        late_dip + dip_len
    );
}
