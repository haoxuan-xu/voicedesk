//! Integration tests for runtime language-model availability probing and subprocess helper
//! wiring.
//!
//! Launches this test binary itself with `--helper <mode>` as a fake local LLM helper subprocess.

#[path = "llm_subprocess/async_load.rs"]
mod async_load;
#[path = "llm_subprocess/harness.rs"]
mod harness;
#[path = "llm_subprocess/support.rs"]
mod support;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::panic::catch_unwind;
use std::process::{ExitCode, exit};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use dictation_api::{ModelStore, SecretStore};
use dictation_types::{ModelId, PlatformTarget, ProviderId};
use llm_local::LlmLocalConfig;
use llm_local::model_facts as local_facts;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use runtime::{LlmAvailability, LlmUnavailableKind, check_llm_model, list_llm_availability};
use support::{
    MemorySecrets, SAMPLE_BYTES, TempDir, asr_descriptor, cloud_llm_descriptor,
    downloadable_local_llm_descriptor, helper_command, llm_descriptor, run_helper,
};

fn check_llm_model_maps_available_missing_crash_and_every_unavailable_reason() {
    let config = LlmLocalConfig::bundled().unwrap();
    let entry = llm_descriptor("sys-llm", "fake-llm", PlatformTarget::ALL.to_vec());

    let missing = check_llm_model(&entry, &BTreeMap::new(), &config, None, None);
    assert!(matches!(
        missing,
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::HelperMissing,
            ..
        }
    ));

    let helpers = BTreeMap::from([(ProviderId::new("fake-llm"), helper_command("available"))]);
    assert_eq!(
        check_llm_model(&entry, &helpers, &config, None, None),
        LlmAvailability::Available
    );

    let cases = [
        ("unavailable-os", LlmUnavailableKind::UnsupportedOsVersion),
        ("unavailable-disabled", LlmUnavailableKind::FeatureDisabled),
        (
            "unavailable-hardware",
            LlmUnavailableKind::UnsupportedHardware,
        ),
        ("unavailable-not-ready", LlmUnavailableKind::ModelNotReady),
        ("unavailable-other", LlmUnavailableKind::Other),
        ("crash", LlmUnavailableKind::Other),
    ];
    for (mode, expected_kind) in cases {
        let helpers = BTreeMap::from([(ProviderId::new("fake-llm"), helper_command(mode))]);
        let result = check_llm_model(&entry, &helpers, &config, None, None);
        assert!(
            matches!(
                result,
                LlmAvailability::Unavailable { kind, .. } if kind == expected_kind
            ),
            "{mode}: expected {expected_kind:?}, got {result:?}"
        );
    }

    let cloud = cloud_llm_descriptor("cloud-llm", "cloud.api_key", PlatformTarget::ALL.to_vec());
    assert!(matches!(
        check_llm_model(&cloud, &BTreeMap::new(), &config, None, None),
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::Other,
            ..
        }
    ));
    let secrets = Arc::new(MemorySecrets::default());
    let store: Arc<dyn SecretStore> = Arc::clone(&secrets) as Arc<dyn SecretStore>;
    assert!(matches!(
        check_llm_model(&cloud, &BTreeMap::new(), &config, None, Some(&store)),
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::SecretMissing,
            ..
        }
    ));
    secrets.set("cloud.api_key", "sk-test");
    assert_eq!(
        check_llm_model(&cloud, &BTreeMap::new(), &config, None, Some(&store)),
        LlmAvailability::Available
    );
}

fn downloadable_local_llm_availability_checks_helper_and_store_without_spawning_helper() {
    let config = LlmLocalConfig::bundled().unwrap();
    let local = downloadable_local_llm_descriptor("local-mt", PlatformTarget::ALL.to_vec());
    let dir = TempDir::new("downloadable-local");
    let catalog = ModelCatalog::new(vec![local.clone()]).unwrap();
    let model_store = Arc::new(
        LocalModelStore::new(
            catalog,
            dir.0.join("store"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let models: Arc<dyn ModelStore> = Arc::clone(&model_store) as Arc<dyn ModelStore>;

    assert!(matches!(
        check_llm_model(&local, &BTreeMap::new(), &config, Some(&models), None),
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::HelperMissing,
            ..
        }
    ));

    let crash_helpers = BTreeMap::from([(
        ProviderId::new(local_facts::LLAMA_CPP_ENGINE_ID),
        helper_command("crash"),
    )]);

    assert!(matches!(
        check_llm_model(&local, &crash_helpers, &config, Some(&models), None),
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::ModelNotReady,
            ..
        }
    ));

    let import_src = dir.0.join("src");
    fs::create_dir_all(&import_src).unwrap();
    fs::write(import_src.join("weights.gguf"), SAMPLE_BYTES).unwrap();
    model_store
        .import_local(&ModelId::new("local-mt"), &import_src)
        .unwrap();
    assert_eq!(
        check_llm_model(&local, &crash_helpers, &config, Some(&models), None),
        LlmAvailability::Available
    );
}

fn list_llm_availability_filters_by_kind_and_platform_and_probes_each_helper() {
    let config = LlmLocalConfig::bundled().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    secrets.set("ready.api_key", "sk-ready");
    let store: Arc<dyn SecretStore> = Arc::clone(&secrets) as Arc<dyn SecretStore>;
    let local_not_installed =
        downloadable_local_llm_descriptor("local-not-installed", vec![PlatformTarget::MacosArm64]);
    let catalog = ModelCatalog::new(vec![
        asr_descriptor("speech-model"),
        local_not_installed,
        llm_descriptor(
            "ready-llm",
            "engine-ready",
            vec![PlatformTarget::MacosArm64],
        ),
        llm_descriptor(
            "disabled-llm",
            "engine-disabled",
            vec![PlatformTarget::MacosArm64, PlatformTarget::MacosX64],
        ),
        llm_descriptor(
            "missing-helper-llm",
            "engine-missing",
            vec![PlatformTarget::MacosArm64],
        ),
        llm_descriptor(
            "other-os-llm",
            "engine-ready",
            vec![PlatformTarget::LinuxX64],
        ),
        cloud_llm_descriptor(
            "cloud-ready-llm",
            "ready.api_key",
            vec![PlatformTarget::MacosArm64, PlatformTarget::LinuxX64],
        ),
        cloud_llm_descriptor(
            "cloud-needs-key-llm",
            "missing.api_key",
            vec![PlatformTarget::MacosArm64, PlatformTarget::LinuxX64],
        ),
    ])
    .unwrap();
    let dir = TempDir::new("list-availability");
    let models: Arc<dyn ModelStore> = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.join("store"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let helpers = BTreeMap::from([
        (
            ProviderId::new(local_facts::LLAMA_CPP_ENGINE_ID),
            helper_command("crash"),
        ),
        (ProviderId::new("engine-ready"), helper_command("available")),
        (
            ProviderId::new("engine-disabled"),
            helper_command("unavailable-disabled"),
        ),
    ]);

    let listed = list_llm_availability(
        &catalog,
        Some(PlatformTarget::MacosArm64),
        &helpers,
        &config,
        Some(&models),
        Some(&store),
    );
    let ids: Vec<&str> = listed
        .iter()
        .map(|item| item.descriptor.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "local-not-installed",
            "ready-llm",
            "disabled-llm",
            "missing-helper-llm",
            "cloud-ready-llm",
            "cloud-needs-key-llm",
        ]
    );
    assert!(matches!(
        listed[0].availability,
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::ModelNotReady,
            ..
        }
    ));
    assert_eq!(listed[1].availability, LlmAvailability::Available);
    assert!(matches!(
        listed[2].availability,
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::FeatureDisabled,
            ..
        }
    ));
    assert!(matches!(
        listed[3].availability,
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::HelperMissing,
            ..
        }
    ));
    assert_eq!(listed[4].availability, LlmAvailability::Available);
    assert!(matches!(
        listed[5].availability,
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::SecretMissing,
            ..
        }
    ));
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.get(1).map(String::as_str) == Some("--helper") {
        return run_helper(&args[2..]);
    }

    thread::spawn(|| {
        thread::sleep(Duration::from_secs(30));
        eprintln!("runtime llm_subprocess integration tests hung past safety deadline");
        exit(1);
    });

    let tests: &[(&str, fn())] = &[
        (
            "check_llm_model_maps_available_missing_crash_and_every_unavailable_reason",
            check_llm_model_maps_available_missing_crash_and_every_unavailable_reason,
        ),
        (
            "downloadable_local_llm_availability_checks_helper_and_store_without_spawning_helper",
            downloadable_local_llm_availability_checks_helper_and_store_without_spawning_helper,
        ),
        (
            "list_llm_availability_filters_by_kind_and_platform_and_probes_each_helper",
            list_llm_availability_filters_by_kind_and_platform_and_probes_each_helper,
        ),
        (
            "local_llm_loading_does_not_block_dictation_shortcuts_and_supports_async_reconnect",
            async_load::local_llm_loading_does_not_block_dictation_shortcuts_and_supports_async_reconnect,
        ),
        (
            "switching_away_from_loading_local_llm_cancels_load_and_cleans_up_subprocess",
            async_load::switching_away_from_loading_local_llm_cancels_load_and_cleans_up_subprocess,
        ),
    ];

    let mut failed = 0;
    for (name, test) in tests {
        let passed = catch_unwind(test).is_ok();
        println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
        failed += usize::from(!passed);
    }
    println!("{} passed, {failed} failed", tests.len() - failed);
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
