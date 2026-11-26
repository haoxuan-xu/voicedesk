//! Real-model end-to-end tests driving shipped `model-catalog.json` local language models through
//! `llama-cpp-llm` and `product.conf.json` prompts.
//!
//! Marked `#[ignore]` for default test runs; set `LLAMA_CPP_LLM_MODELS_DIR` and run with
//! `--ignored --nocapture --test-threads=1`.

use std::env;
use std::path::{Path, PathBuf};
use std::time::Instant;

use dictation_api::LlmEngine;
use dictation_types::{ErrorKind, Language, LlmMessage, LlmRequest, ModelDescriptor, ModelId};
use llm_local::{
    Availability, LlmLocalConfig, SubprocessCommand, SubprocessLlmEngine,
    format_target_language_for_model, parse_llama_cpp_spec,
};
use model_store::ModelCatalog;
use serde_json::Value;

const ENV_HELPER: &str = "LLAMA_CPP_LLM_HELPER";
const ENV_MODELS_DIR: &str = "LLAMA_CPP_LLM_MODELS_DIR";
const ENV_DEVICE: &str = "LLAMA_CPP_LLM_DEVICE";
const ENV_THREADS: &str = "LLAMA_CPP_LLM_THREADS";

const PRODUCT_JSON: &str = include_str!("../../../product.conf.json");

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .to_path_buf()
}

fn require_dir_env(var: &str, hint: &str) -> PathBuf {
    let raw = env::var_os(var).unwrap_or_else(|| panic!("{var} must be set ({hint})"));
    assert!(!raw.is_empty(), "{var} must not be empty ({hint})");
    let path = PathBuf::from(raw);
    if path.is_dir() {
        return path;
    }
    if path.is_relative() {
        let from_workspace = workspace_root().join(&path);
        if from_workspace.is_dir() {
            return from_workspace;
        }
    }
    panic!(
        "{var} does not point to an existing directory: {}",
        path.display()
    );
}

fn resolve_helper_path() -> PathBuf {
    if let Some(raw) = env::var_os(ENV_HELPER) {
        let path = PathBuf::from(raw);
        assert!(
            path.is_file(),
            "{ENV_HELPER} does not point to an existing file: {}",
            path.display()
        );
        return path;
    }
    #[cfg(feature = "llama-cpp")]
    {
        PathBuf::from(env!("CARGO_BIN_EXE_llama-cpp-llm"))
    }
    #[cfg(not(feature = "llama-cpp"))]
    {
        panic!(
            "enable `--features llama-cpp` or set {ENV_HELPER} to the compiled llama-cpp-llm binary"
        );
    }
}

fn catalog_engine_for(model_id: &str, models_dir: &Path) -> (SubprocessLlmEngine, ModelDescriptor) {
    let catalog = ModelCatalog::load(&workspace_root().join("model-catalog.json"))
        .expect("shipped model catalog loads");
    let descriptor = catalog
        .get(&ModelId::new(model_id))
        .unwrap_or_else(|| panic!("model '{model_id}' must exist in model-catalog.json"))
        .clone();
    let spec = parse_llama_cpp_spec(&descriptor).expect("shipped catalog entry spec");
    let model_file = spec.model_path(models_dir);
    assert!(
        model_file.is_file(),
        "expected model weights at {}",
        model_file.display()
    );
    let config = LlmLocalConfig::bundled().expect("bundled llm-local config");
    let device = env::var(ENV_DEVICE).unwrap_or_else(|_| {
        config
            .execution_provider_for(&descriptor.engine)
            .expect("execution provider configured")
            .to_owned()
    });
    let threads = env::var(ENV_THREADS)
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or_else(|| config.threads());
    let args = spec
        .helper_args(models_dir, &device, threads, config.penalty_last_n)
        .expect("helper args");
    let engine = SubprocessLlmEngine::new(
        descriptor.engine.clone(),
        spec.capabilities(),
        SubprocessCommand::new(resolve_helper_path()).with_args(args),
        config.for_model_load(),
    )
    .expect("valid subprocess engine");
    (engine, descriptor)
}

fn product_initial_prompt(key: &str) -> String {
    let parsed: Value = serde_json::from_str(PRODUCT_JSON).expect("valid product.conf.json");
    parsed["app"]["initialSettings"][key]
        .as_str()
        .unwrap_or_else(|| panic!("missing app.initialSettings.{key}"))
        .to_owned()
}

#[test]
#[ignore = "requires LLAMA_CPP_LLM_MODELS_DIR containing Hy-MT2-1.8B-Q4_K_M.gguf"]
fn real_hymt2_q4_translates_sentences_including_zh_tw_and_reports_truncation() {
    let models_dir = require_dir_env(
        ENV_MODELS_DIR,
        "set LLAMA_CPP_LLM_MODELS_DIR to the directory containing Hy-MT2-1.8B-Q4_K_M.gguf",
    );
    let (engine, descriptor) = catalog_engine_for("hy-mt2-1.8b-q4-k-m", &models_dir);

    let load_started = Instant::now();
    let availability = engine
        .check_availability()
        .expect("Hy-MT2 availability check");
    let load_ms = load_started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(availability, Availability::Available);
    eprintln!("Hy-MT2-1.8B Q4_K_M load: {load_ms:.1} ms");

    let prompt_template = product_initial_prompt("translationPrompt");

    let cases = [
        (
            "en->zh",
            "zh",
            "Hey, I am running about ten minutes late because the traffic on the bridge is backed up.",
        ),
        (
            "en->zh-TW",
            "zh-TW",
            "Hey, I am running about ten minutes late because the traffic on the bridge is backed up.",
        ),
        (
            "en->ja",
            "ja",
            "Hey, I am running about ten minutes late because the traffic on the bridge is backed up.",
        ),
        (
            "zh->en",
            "en",
            "\u{6211}\u{521A}\u{5230}\u{5730}\u{94C1}\u{53E3}\u{FF0C}\u{5927}\u{6982}\u{8FD8}\u{6709}\u{5341}\u{5206}\u{949F}\u{5230}\u{5496}\u{5561}\u{9986}\u{3002}",
        ),
    ];

    for (label, target_tag, source_text) in cases {
        let lang = Language::parse(target_tag).expect("valid target tag");
        let target_label =
            format_target_language_for_model(&descriptor, &lang).unwrap_or_else(|| lang.code());
        let system_prompt = prompt_template.replace("{target_language}", &target_label);
        let request = LlmRequest::new(vec![
            LlmMessage::system(system_prompt),
            LlmMessage::user(source_text),
        ]);

        let started = Instant::now();
        let completion = engine
            .complete_text(request)
            .unwrap_or_else(|err| panic!("Hy-MT2 {label} translation failed: {err}"));
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let output = completion.text.trim();
        assert!(!completion.truncated, "{label}: unexpected truncation");
        assert!(!output.is_empty(), "{label}: empty translation");
        assert!(
            !output.contains("hy_User") && !output.contains("hy_Assistant"),
            "{label}: raw template token leaked into output: {output:?}"
        );
        match target_tag {
            "en" => assert!(
                output.chars().any(|c| c.is_ascii_alphabetic()),
                "{label}: expected English output, got {output:?}"
            ),
            "ja" => assert!(
                output
                    .chars()
                    .any(|c| ('\u{3040}'..='\u{30FF}').contains(&c)),
                "{label}: expected Japanese kana in output, got {output:?}"
            ),
            "zh" => assert!(
                output
                    .chars()
                    .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
                "{label}: expected Chinese characters in output, got {output:?}"
            ),
            "zh-TW" => {
                let trad_markers = ['\u{9072}', '\u{9418}', '\u{70BA}', '\u{6A4B}', '\u{64C1}'];
                assert!(
                    output.chars().any(|c| trad_markers.contains(&c)),
                    "{label}: expected Traditional Chinese characters (target={target_label}), got {output:?}"
                );
            }
            _ => {}
        }
        eprintln!(
            "Hy-MT2-1.8B Q4_K_M [{label}] target={target_label:?} ({elapsed_ms:.1} ms, usage={:?}): {output}",
            completion.usage
        );
    }

    let lang = Language::parse("en").expect("valid target tag");
    let target_label = format_target_language_for_model(&descriptor, &lang).unwrap();
    let mut truncated_req = LlmRequest::new(vec![
        LlmMessage::system(prompt_template.replace("{target_language}", &target_label)),
        LlmMessage::user(
            "\u{6211}\u{521A}\u{5230}\u{5730}\u{94C1}\u{53E3}\u{FF0C}\u{5927}\u{6982}\u{8FD8}\u{6709}\u{5341}\u{5206}\u{949F}\u{5230}\u{5496}\u{5561}\u{9986}\u{FF0C}\u{4F60}\u{5148}\u{5E2E}\u{6211}\u{70B9}\u{4E00}\u{676F}\u{51B0}\u{7F8E}\u{5F0F}\u{5427}\u{3002}",
        ),
    ]);
    truncated_req.max_tokens = Some(4);
    let truncated = engine
        .complete_text(truncated_req)
        .expect("capped request finishes");
    assert!(
        truncated.truncated,
        "hitting max_tokens=4 must report truncated=true, got {truncated:?}"
    );
    eprintln!(
        "Hy-MT2-1.8B Q4_K_M [truncated cap=4]: truncated={}, usage={:?}, partial={:?}",
        truncated.truncated, truncated.usage, truncated.text
    );

    engine.shutdown();
}

#[test]
#[ignore = "requires LLAMA_CPP_LLM_MODELS_DIR containing Qwen3.5-4B-Q4_K_M.gguf"]
fn real_qwen35_4b_corrects_sentence_with_thinking_disabled() {
    let models_dir = require_dir_env(
        ENV_MODELS_DIR,
        "set LLAMA_CPP_LLM_MODELS_DIR to the directory containing Qwen3.5-4B-Q4_K_M.gguf",
    );
    let (engine, _descriptor) = catalog_engine_for("qwen3.5-4b-q4-k-m", &models_dir);

    let load_started = Instant::now();
    let availability = engine
        .check_availability()
        .expect("Qwen3.5-4B availability check");
    let load_ms = load_started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(availability, Availability::Available);
    eprintln!("Qwen3.5-4B Q4_K_M load: {load_ms:.1} ms");

    let system_prompt = product_initial_prompt("correctionPrompt");
    let input = concat!(
        "\u{660E}\u{5929}\u{4E0A}\u{5348}\u{4E5D}\u{70B9}\u{54B1}\u{4EEC}\u{5728}\u{4E09}\u{697C}",
        "\u{4F1A}\u{4E00}\u{5BA4}\u{5F00}\u{4F1A}\u{4F60}\u{8BB0}\u{7684}\u{628A}\u{4E0A}\u{5468}",
        "\u{7684}\u{6570}\u{636E}\u{62A5}\u{8868}\u{5E26}\u{8FC7}\u{6765}\u{987A}\u{4FBF}\u{53EB}",
        "\u{4E00}\u{4E0B}\u{8001}\u{738B}"
    );
    let expected_room = "\u{4F1A}\u{8BAE}\u{5BA4}";
    let expected_remember = "\u{8BB0}\u{5F97}";
    let request = LlmRequest::new(vec![
        LlmMessage::system(system_prompt),
        LlmMessage::user(input),
    ]);

    let started = Instant::now();
    let completion = engine
        .complete_text(request)
        .expect("Qwen3.5-4B correction succeeds");
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let output = completion.text.trim();
    assert!(!completion.truncated, "normal correction must not truncate");
    assert!(!output.is_empty(), "empty correction output");
    assert!(
        !output.contains("<think>") && !output.contains("</think>"),
        "thinking mode must remain disabled, got {output:?}"
    );
    assert!(
        output.contains(expected_room) && output.contains(expected_remember),
        "expected typos corrected, got {output:?}"
    );
    eprintln!(
        "Qwen3.5-4B Q4_K_M [correction #1] ({elapsed_ms:.1} ms, usage={:?}): {output}",
        completion.usage
    );

    let second_input = concat!(
        "\u{4E0B}\u{5468}\u{4E8C}\u{4E0B}\u{5348}\u{4E09}\u{70B9}\u{4EA7}\u{54C1}\u{8BC4}\u{5BA1}",
        "\u{8BB0}\u{7684}\u{5E26}\u{4E0A}\u{6700}\u{65B0}\u{7248}\u{672C}\u{7684}\u{8BBE}\u{8BA1}\u{7A3F}"
    );
    let second_started = Instant::now();
    let second = engine
        .complete_text(LlmRequest::new(vec![
            LlmMessage::system(product_initial_prompt("correctionPrompt")),
            LlmMessage::user(second_input),
        ]))
        .expect("Qwen3.5-4B cached-prefix correction succeeds");
    let second_ms = second_started.elapsed().as_secs_f64() * 1000.0;
    let second_out = second.text.trim();
    assert!(!second.truncated, "follow-up correction must not truncate");
    assert!(
        second_out.contains(expected_remember),
        "expected typo corrected on follow-up, got {second_out:?}"
    );
    assert!(
        !second_out.contains(expected_room),
        "previous user utterance leaked into cached-prefix follow-up: {second_out:?}"
    );
    eprintln!(
        "Qwen3.5-4B Q4_K_M [correction #2 cached] ({second_ms:.1} ms, usage={:?}): {second_out}",
        second.usage
    );

    engine.shutdown();
}

fn collect_deltas_and_usage(
    engine: &SubprocessLlmEngine,
    request: LlmRequest,
) -> (Vec<String>, Option<dictation_types::TokenUsage>, bool) {
    let chunks = engine
        .complete(request)
        .expect("completion starts")
        .collect::<Result<Vec<_>, _>>()
        .expect("completion finishes cleanly");
    let (last, rest) = chunks.split_last().expect("final chunk present");
    assert!(last.is_final);
    let deltas = rest.iter().map(|chunk| chunk.delta.clone()).collect();
    (deltas, last.usage, last.truncated)
}

fn assert_prefix_cache_matches_uncached(
    model_id: &str,
    models_dir: &Path,
    first_sys: &str,
    second_sys: &str,
    input_a: &str,
    input_b: &str,
) {
    let make_req = |sys: &str, user: &str| {
        let mut req = LlmRequest::new(vec![LlmMessage::system(sys), LlmMessage::user(user)]);
        req.stream = Some(true);
        req
    };
    let (warm_engine, _) = catalog_engine_for(model_id, models_dir);
    assert_eq!(
        warm_engine.check_availability().expect("warm availability"),
        Availability::Available
    );
    let warm_a = collect_deltas_and_usage(&warm_engine, make_req(first_sys, input_a));
    let warm_b = collect_deltas_and_usage(&warm_engine, make_req(first_sys, input_b));
    let warm_switched = collect_deltas_and_usage(&warm_engine, make_req(second_sys, input_b));
    let oversized_input = "word ".repeat(3000);
    let err = warm_engine
        .complete_text(make_req(second_sys, &oversized_input))
        .expect_err("oversized prompt must fail and clear cached prefix state");
    assert_eq!(err.kind, ErrorKind::LlmEngine);
    let warm_after_err = collect_deltas_and_usage(&warm_engine, make_req(second_sys, input_a));
    warm_engine.shutdown();

    let run_fresh = |sys: &str, user: &str| {
        let (engine, _) = catalog_engine_for(model_id, models_dir);
        assert_eq!(
            engine.check_availability().expect("fresh availability"),
            Availability::Available
        );
        let result = collect_deltas_and_usage(&engine, make_req(sys, user));
        engine.shutdown();
        result
    };
    assert_eq!(
        warm_a,
        run_fresh(first_sys, input_a),
        "first run must match uncached token stream"
    );
    assert_eq!(
        warm_b,
        run_fresh(first_sys, input_b),
        "cached-prefix run for a different input must match uncached token-for-token"
    );
    assert_eq!(
        warm_switched,
        run_fresh(second_sys, input_b),
        "updated system prompt must recompute and match uncached token-for-token"
    );
    assert_eq!(
        warm_after_err,
        run_fresh(second_sys, input_a),
        "post-error run must recompute cleanly and match uncached token-for-token"
    );
}

#[test]
#[ignore = "requires LLAMA_CPP_LLM_MODELS_DIR containing Qwen3.5-4B-Q4_K_M.gguf"]
fn real_qwen35_4b_prefix_cache_matches_uncached_token_for_token() {
    let models_dir = require_dir_env(
        ENV_MODELS_DIR,
        "set LLAMA_CPP_LLM_MODELS_DIR to the directory containing Qwen3.5-4B-Q4_K_M.gguf",
    );
    let base_prompt = product_initial_prompt("correctionPrompt");
    let dict_prompt = format!("{base_prompt}\nDictionary terms: VoiceDeck, Metal");
    let input_a = concat!(
        "\u{660E}\u{5929}\u{4E0A}\u{5348}\u{4E5D}\u{70B9}\u{54B1}\u{4EEC}\u{5728}\u{4E09}\u{697C}",
        "\u{4F1A}\u{4E00}\u{5BA4}\u{5F00}\u{4F1A}\u{4F60}\u{8BB0}\u{7684}\u{628A}\u{4E0A}\u{5468}",
        "\u{7684}\u{6570}\u{636E}\u{62A5}\u{8868}\u{5E26}\u{8FC7}\u{6765}\u{987A}\u{4FBF}\u{53EB}",
        "\u{4E00}\u{4E0B}\u{8001}\u{738B}"
    );
    let input_b = concat!(
        "\u{4E0B}\u{5468}\u{4E8C}\u{4E0B}\u{5348}\u{4E09}\u{70B9}\u{4EA7}\u{54C1}\u{8BC4}\u{5BA1}",
        "\u{8BB0}\u{7684}\u{5E26}\u{4E0A}\u{6700}\u{65B0}\u{7248}\u{672C}\u{7684}\u{8BBE}\u{8BA1}\u{7A3F}"
    );
    assert_prefix_cache_matches_uncached(
        "qwen3.5-4b-q4-k-m",
        &models_dir,
        &base_prompt,
        &dict_prompt,
        input_a,
        input_b,
    );
}

#[test]
#[ignore = "requires LLAMA_CPP_LLM_MODELS_DIR containing Hy-MT2-1.8B-Q4_K_M.gguf"]
fn real_hymt2_q4_prefix_cache_matches_uncached_token_for_token() {
    let models_dir = require_dir_env(
        ENV_MODELS_DIR,
        "set LLAMA_CPP_LLM_MODELS_DIR to the directory containing Hy-MT2-1.8B-Q4_K_M.gguf",
    );
    let prompt_template = product_initial_prompt("translationPrompt");
    let (_, descriptor) = catalog_engine_for("hy-mt2-1.8b-q4-k-m", &models_dir);
    let system_for = |tag: &str| {
        let lang = Language::parse(tag).expect("valid target tag");
        let target_label =
            format_target_language_for_model(&descriptor, &lang).unwrap_or_else(|| lang.code());
        prompt_template.replace("{target_language}", &target_label)
    };
    let sys_en = system_for("en");
    let sys_ja = system_for("ja");
    let input_a = concat!(
        "\u{6211}\u{521A}\u{5230}\u{5730}\u{94C1}\u{53E3}\u{FF0C}\u{5927}\u{6982}",
        "\u{8FD8}\u{6709}\u{5341}\u{5206}\u{949F}\u{5230}\u{5496}\u{5561}\u{9986}\u{3002}"
    );
    let input_b = concat!(
        "\u{4ECA}\u{5929}\u{4E0B}\u{5348}\u{7684}\u{4F1A}\u{8BAE}\u{6539}\u{5230}",
        "\u{4E09}\u{70B9}\u{534A}\u{5F00}\u{59CB}\u{3002}"
    );
    assert_prefix_cache_matches_uncached(
        "hy-mt2-1.8b-q4-k-m",
        &models_dir,
        &sys_en,
        &sys_ja,
        input_a,
        input_b,
    );
}
