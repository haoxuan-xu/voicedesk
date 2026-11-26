use super::*;

fn valid_args() -> Vec<&'static str> {
    vec![
        "--model",
        "weights.gguf",
        "--family",
        "hy-mt2",
        "--context-length",
        "2048",
        "--batch-size",
        "512",
        "--gpu-layers",
        "999",
        "--device",
        "metal",
        "--threads",
        "4",
    ]
}

#[test]
fn parses_separate_and_inline_arguments() {
    let separate = parse(valid_args()).expect("valid separate args");
    assert_eq!(separate.model_path, PathBuf::from("weights.gguf"));
    assert_eq!(separate.family, ChatTemplateFamily::HyMt2);
    assert!(!separate.disable_thinking);
    assert_eq!(separate.context_length.to_string(), "2048");
    assert_eq!(separate.batch_size.to_string(), "512");
    assert_eq!(separate.gpu_layers.to_string(), "999");
    assert_eq!(separate.device, "metal");
    assert_eq!(separate.threads.to_string(), "4");
    assert_eq!(separate.seed, None);

    let inline = parse([
        "--model=weights.gguf",
        "--family=qwen3.5",
        "--disable-thinking",
        "--context-length=2048",
        "--batch-size=512",
        "--max-tokens=512",
        "--gpu-layers=0",
        "--device=cpu",
        "--threads=2",
        "--seed=7",
        "--temperature=0.7",
        "--top-p=0.8",
        "--top-k=20",
        "--repetition-penalty=1.0",
        "--presence-penalty=1.5",
        "--penalty-last-n=256",
    ])
    .expect("valid inline args");
    assert_eq!(inline.family, ChatTemplateFamily::Qwen35);
    assert!(inline.disable_thinking);
    assert_eq!(inline.gpu_layers, 0);
    assert_eq!(inline.device, "cpu");
    assert_eq!(inline.threads, 2);
    assert_eq!(inline.seed.map(|s| s.to_string()), Some("7".to_owned()));
    assert_eq!(
        inline.max_tokens.map(|v| v.to_string()),
        Some("512".to_owned())
    );
    assert_eq!(
        inline.penalty_last_n.map(|v| v.to_string()),
        Some("256".to_owned())
    );
}

#[test]
fn rejects_missing_required_arguments() {
    let pairs = [
        "--model",
        "--family",
        "--context-length",
        "--batch-size",
        "--gpu-layers",
        "--device",
        "--threads",
    ];
    for flag in pairs {
        let base = valid_args();
        let filtered: Vec<&str> = base
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|pair| pair[0] != flag)
            .flat_map(|pair| pair.iter().copied())
            .collect();
        let err = parse(filtered).expect_err(flag);
        assert!(err.contains(flag), "{flag}: {err}");
    }
}

#[test]
fn rejects_invalid_values_duplicates_and_unknown_flags() {
    let err = parse([
        "--model=weights.gguf",
        "--family=hy-mt2",
        "--disable-thinking",
        "--context-length=256",
        "--batch-size=128",
        "--gpu-layers=0",
        "--device=cpu",
        "--threads=1",
    ])
    .unwrap_err();
    assert!(err.contains("--disable-thinking"), "{err}");

    let err = parse([
        "--model=weights.gguf",
        "--family=unknown-family",
        "--context-length=256",
        "--batch-size=128",
        "--gpu-layers=0",
        "--device=cpu",
        "--threads=1",
    ])
    .unwrap_err();
    assert!(err.contains("unknown-family"), "{err}");

    let err = parse([
        "--model=weights.gguf",
        "--family=qwen3.5",
        "--context-length=256",
        "--batch-size=128",
        "--gpu-layers=0",
        "--device=cpu",
        "--threads=1",
        "--presence-penalty=1.5",
    ])
    .unwrap_err();
    assert!(err.contains("--penalty-last-n"), "{err}");

    let err = parse([
        "--model=weights.gguf",
        "--family=hy-mt2",
        "--context-length=128",
        "--batch-size=256",
        "--gpu-layers=0",
        "--device=cpu",
        "--threads=1",
    ])
    .unwrap_err();
    assert!(err.contains("--batch-size"), "{err}");

    let err = parse([
        "--model=weights.gguf",
        "--family=hy-mt2",
        "--context-length=0",
        "--batch-size=1",
        "--gpu-layers=0",
        "--device=cpu",
        "--threads=1",
    ])
    .unwrap_err();
    assert!(err.contains("--context-length"), "{err}");

    let err = parse([
        "--model=weights.gguf",
        "--family=hy-mt2",
        "--context-length=128",
        "--batch-size=128",
        "--gpu-layers=0",
        "--device=cpu",
        "--threads=0",
    ])
    .unwrap_err();
    assert!(err.contains("--threads"), "{err}");

    let mut dup = valid_args();
    dup.extend(["--device", "cpu"]);
    assert!(parse(dup).unwrap_err().contains("duplicate"));

    let mut unknown = valid_args();
    unknown.push("--unknown");
    assert!(parse(unknown).unwrap_err().contains("unknown"));
}
