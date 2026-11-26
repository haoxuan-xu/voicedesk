use dictation_types::{AppError, ErrorKind, ModelId};
use pipeline::PipelineEvent;

use super::fakes::{CloudReply, LocalReply};
use super::{
    CLOUD_A_ID, CLOUD_B_ID, LOCAL_06B_ID, LOCAL_17B_ID, LOCAL_BACKUP_ID, UNINSTALLED_LOCAL_ID,
    cloud_descriptor, complete_dictation, make_setup, make_setup_with_cloud,
    make_setup_with_clouds, start_harness, start_local_chain_harness, tap, wait_created,
    wait_failed, wait_for, wait_start_failed,
};
use crate::RuntimeEvent;

#[test]
fn ordered_cloud_and_local_models_fall_back_on_retryable_errors_and_stop_on_auth_errors() {
    let h = start_harness("cloud-fallback-order");
    let mut ts = 1;
    h.secrets.set("provider_a.api_key", "secret-a");
    h.secrets.set("provider_b.api_key", "secret-b");

    {
        let mut replies = h.replies.lock().unwrap();
        replies.insert(
            CLOUD_A_ID.to_owned(),
            CloudReply::Fail(AppError::network("cloud A unreachable")),
        );
        replies.insert(
            CLOUD_B_ID.to_owned(),
            CloudReply::Fail(AppError::timeout("cloud B timed out")),
        );
    }
    h.runtime
        .configure(make_setup(CLOUD_A_ID, &[CLOUD_B_ID, LOCAL_BACKUP_ID], true));
    wait_created(&h.created_rx, &[CLOUD_A_ID, CLOUD_B_ID]);

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Local fallback text"]);
    assert_eq!(*h.cloud_calls.lock().unwrap(), [CLOUD_A_ID, CLOUD_B_ID]);

    h.cloud_calls.lock().unwrap().clear();
    h.replies.lock().unwrap().insert(
        CLOUD_B_ID.to_owned(),
        CloudReply::Text("From cloud B first".to_owned()),
    );
    h.runtime.configure(make_setup(
        CLOUD_B_ID,
        &[CLOUD_A_ID, LOCAL_BACKUP_ID],
        false,
    ));
    wait_created(&h.created_rx, &[CLOUD_B_ID, CLOUD_A_ID]);
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["From cloud B first"]);
    assert_eq!(*h.cloud_calls.lock().unwrap(), [CLOUD_B_ID]);

    h.cloud_calls.lock().unwrap().clear();
    h.replies.lock().unwrap().insert(
        CLOUD_B_ID.to_owned(),
        CloudReply::Fail(AppError::authentication_failed("rejected API key")),
    );
    tap(&h.hotkeys, &mut ts);
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::Listening(_)).then_some(())
    });
    tap(&h.hotkeys, &mut ts);
    let err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => Some(error),
        RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => {
            panic!("authentication failure must not fall back to backup engine")
        }
        _ => None,
    });
    assert_eq!(err.kind, ErrorKind::AuthenticationFailed, "{err}");
    assert_eq!(*h.cloud_calls.lock().unwrap(), [CLOUD_B_ID]);
    assert!(h.injector.take().is_empty());
}

#[test]
fn broken_fallback_models_are_skipped_while_primary_still_dictates() {
    let h = start_harness("skip-broken-fallbacks");
    let mut ts = 1;

    h.runtime.configure(make_setup(
        LOCAL_BACKUP_ID,
        &["missing-from-catalog", CLOUD_A_ID],
        false,
    ));
    wait_for(&h.rx, |event| match event {
        RuntimeEvent::ModelLoaded(id) if id == ModelId::new(LOCAL_BACKUP_ID) => Some(()),
        RuntimeEvent::Failed(error) => panic!("broken fallback must not fail setup: {error}"),
        _ => None,
    });
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Local fallback text"]);

    h.secrets.set("provider_b.api_key", "secret-b");
    h.replies.lock().unwrap().insert(
        CLOUD_B_ID.to_owned(),
        CloudReply::Text("From cloud B".to_owned()),
    );
    h.runtime.configure(make_setup(
        CLOUD_B_ID,
        &["missing-from-catalog", CLOUD_A_ID],
        false,
    ));
    wait_created(&h.created_rx, &[CLOUD_B_ID]);
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["From cloud B"]);

    h.secrets.set("provider_a.api_key", "secret-a");
    h.replies.lock().unwrap().insert(
        CLOUD_B_ID.to_owned(),
        CloudReply::Fail(AppError::network("cloud B down")),
    );
    h.replies.lock().unwrap().insert(
        CLOUD_A_ID.to_owned(),
        CloudReply::Text("Recovered via cloud A".to_owned()),
    );
    h.runtime.configure(make_setup(
        CLOUD_B_ID,
        &["missing-from-catalog", CLOUD_A_ID],
        false,
    ));
    wait_created(&h.created_rx, &[CLOUD_B_ID, CLOUD_A_ID]);
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Recovered via cloud A"]);
}

#[test]
fn dynamic_provider_cloud_asr_runs_rebuilds_on_endpoint_change_and_skips_uninstalled_local_backup()
{
    let h = start_harness("dynamic-cloud-asr");
    let mut ts = 1;

    let mut dyn_v1 = cloud_descriptor(
        "cloud:provider-x:custom-model",
        "provider-x",
        "cloud_asr.provider-x.api_key",
    );
    dyn_v1.engine_settings.retain(|(k, _)| k != "endpoint");
    dyn_v1.engine_settings.push((
        "endpoint".to_owned(),
        "wss://region-1.example.invalid/ws".to_owned(),
    ));

    h.runtime.configure(make_setup_with_cloud(
        dyn_v1.id.as_str(),
        &[UNINSTALLED_LOCAL_ID, LOCAL_BACKUP_ID],
        false,
        Some(dyn_v1.clone()),
    ));
    assert_eq!(wait_failed(&h.rx).kind, ErrorKind::SecretMissing);
    tap(&h.hotkeys, &mut ts);
    assert_eq!(wait_start_failed(&h.rx).kind, ErrorKind::SecretMissing);

    h.secrets.set("cloud_asr.provider-x.api_key", "secret-x");
    h.replies.lock().unwrap().insert(
        dyn_v1.id.as_str().to_owned(),
        CloudReply::Fail(AppError::network("region 1 down")),
    );
    h.runtime.configure(make_setup_with_cloud(
        dyn_v1.id.as_str(),
        &[UNINSTALLED_LOCAL_ID, LOCAL_BACKUP_ID],
        false,
        Some(dyn_v1.clone()),
    ));
    wait_created(&h.created_rx, &[dyn_v1.id.as_str()]);

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Local fallback text"]);

    let mut dyn_v2 = dyn_v1.clone();
    dyn_v2.engine_settings.retain(|(k, _)| k != "endpoint");
    dyn_v2.engine_settings.push((
        "endpoint".to_owned(),
        "wss://region-2.example.invalid/ws".to_owned(),
    ));
    h.replies.lock().unwrap().insert(
        dyn_v2.id.as_str().to_owned(),
        CloudReply::Text("From region 2".to_owned()),
    );
    h.runtime.configure(make_setup_with_cloud(
        dyn_v2.id.as_str(),
        &[UNINSTALLED_LOCAL_ID, LOCAL_BACKUP_ID],
        false,
        Some(dyn_v2.clone()),
    ));
    wait_created(&h.created_rx, &[dyn_v2.id.as_str()]);

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["From region 2"]);
}

#[test]
fn dynamic_cloud_shortcut_failures_emit_start_failed_or_model_unavailable() {
    let h = start_harness("dynamic-cloud-shortcut-failures");
    let mut ts = 1;

    let dyn_ok = cloud_descriptor(
        "cloud:provider-x:live-model",
        "provider-x",
        "cloud_asr.provider-x.api_key",
    );
    h.secrets.set("cloud_asr.provider-x.api_key", "secret-live");
    h.runtime.configure(make_setup_with_cloud(
        dyn_ok.id.as_str(),
        &[],
        false,
        Some(dyn_ok.clone()),
    ));
    wait_created(&h.created_rx, &[dyn_ok.id.as_str()]);

    h.secrets.delete("cloud_asr.provider-x.api_key");
    tap(&h.hotkeys, &mut ts);
    assert_eq!(wait_start_failed(&h.rx).kind, ErrorKind::SecretMissing);

    let mut dyn_broken = dyn_ok.clone();
    dyn_broken.engine_settings.retain(|(k, _)| k != "protocol");
    h.secrets.set("cloud_asr.provider-x.api_key", "secret-live");
    h.runtime.configure(make_setup_with_cloud(
        dyn_ok.id.as_str(),
        &[],
        false,
        Some(dyn_broken),
    ));
    assert_eq!(wait_failed(&h.rx).kind, ErrorKind::Validation);

    tap(&h.hotkeys, &mut ts);
    let err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::ModelUnavailable(error) => Some(error),
        RuntimeEvent::StartFailed(error) => {
            panic!("invalid primary cloud descriptor must emit ModelUnavailable: {error}")
        }
        RuntimeEvent::ModelMissing => panic!("invalid descriptor must not report ModelMissing"),
        _ => None,
    });
    assert_eq!(err.kind, ErrorKind::Validation);

    let mut empty_setup = make_setup_with_cloud(dyn_ok.id.as_str(), &[], false, None);
    empty_setup.settings.asr_model_id = None;
    h.runtime.configure(empty_setup);
    tap(&h.hotkeys, &mut ts);
    wait_for(&h.rx, |event| match event {
        RuntimeEvent::ModelMissing => Some(()),
        RuntimeEvent::ModelUnavailable(error) | RuntimeEvent::StartFailed(error) => {
            panic!("cleared model selection must report ModelMissing, got {error}")
        }
        _ => None,
    });
}

#[test]
fn local_primary_06b_failure_switches_to_local_17b_and_skips_per_model() {
    let h = start_local_chain_harness("local-06b-to-17b", 2);
    let mut ts = 1;

    {
        let mut replies = h.local_replies.lock().unwrap();
        replies.insert(
            LOCAL_06B_ID.to_owned(),
            LocalReply::Fail(AppError::asr("0.6B worker crashed").with_retryable(true)),
        );
        replies.insert(
            LOCAL_17B_ID.to_owned(),
            LocalReply::Text("Recognised by local 1.7B".to_owned()),
        );
    }

    h.runtime
        .configure(make_setup(LOCAL_06B_ID, &[LOCAL_17B_ID], false));
    wait_for(&h.rx, |event| match event {
        RuntimeEvent::ModelLoaded(id) if id == ModelId::new(LOCAL_06B_ID) => Some(()),
        RuntimeEvent::Failed(error) => panic!("local setup must succeed: {error}"),
        _ => None,
    });

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Recognised by local 1.7B"]);
    assert_eq!(*h.local_calls.lock().unwrap(), [LOCAL_06B_ID, LOCAL_17B_ID]);

    h.local_calls.lock().unwrap().clear();
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Recognised by local 1.7B"]);
    assert_eq!(*h.local_calls.lock().unwrap(), [LOCAL_06B_ID, LOCAL_17B_ID]);

    h.local_calls.lock().unwrap().clear();
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Recognised by local 1.7B"]);
    assert_eq!(*h.local_calls.lock().unwrap(), [LOCAL_17B_ID]);

    h.clock.advance(60_000);
    h.local_calls.lock().unwrap().clear();
    h.local_replies.lock().unwrap().insert(
        LOCAL_06B_ID.to_owned(),
        LocalReply::Text("Recovered local 0.6B".to_owned()),
    );
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Recovered local 0.6B"]);
    assert_eq!(*h.local_calls.lock().unwrap(), [LOCAL_06B_ID]);

    h.local_calls.lock().unwrap().clear();
    h.local_replies.lock().unwrap().insert(
        LOCAL_06B_ID.to_owned(),
        LocalReply::Fail(AppError::cancelled("user cancelled")),
    );
    tap(&h.hotkeys, &mut ts);
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::Listening(_)).then_some(())
    });
    tap(&h.hotkeys, &mut ts);
    wait_for(&h.rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. }) => Some(()),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. })
            if error.kind == ErrorKind::Cancelled =>
        {
            Some(())
        }
        RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => {
            panic!("cancellation must not fall back to 1.7B")
        }
        _ => None,
    });
    assert_eq!(*h.local_calls.lock().unwrap(), [LOCAL_06B_ID]);
    assert!(h.injector.take().is_empty());
}

#[test]
fn multiple_dynamic_cloud_descriptors_fall_back_across_providers_and_regions() {
    let h = start_harness("multi-dynamic-cloud");
    let mut ts = 1;

    let mut region_a = cloud_descriptor(
        "cloud:dashscope:cn-beijing:qwen-asr",
        "dashscope",
        "cloud_asr.dashscope.cn-beijing.api_key",
    );
    region_a.engine_settings.retain(|(k, _)| k != "endpoint");
    region_a.engine_settings.push((
        "endpoint".to_owned(),
        "wss://cn-beijing.example.invalid/ws".to_owned(),
    ));

    let mut region_b = cloud_descriptor(
        "cloud:dashscope:ap-southeast-1:qwen-asr",
        "dashscope",
        "cloud_asr.dashscope.ap-southeast-1.api_key",
    );
    region_b.engine_settings.retain(|(k, _)| k != "endpoint");
    region_b.engine_settings.push((
        "endpoint".to_owned(),
        "wss://ap-southeast-1.example.invalid/ws".to_owned(),
    ));

    let other_provider = cloud_descriptor(
        "cloud:soniox:stt-rt-v6",
        "soniox",
        "cloud_asr.soniox.api_key",
    );

    h.secrets
        .set("cloud_asr.dashscope.cn-beijing.api_key", "secret-cn");
    h.secrets
        .set("cloud_asr.dashscope.ap-southeast-1.api_key", "secret-sg");
    h.secrets.set("cloud_asr.soniox.api_key", "secret-soniox");

    {
        let mut replies = h.replies.lock().unwrap();
        replies.insert(
            region_a.id.as_str().to_owned(),
            CloudReply::Fail(AppError::network("beijing down")),
        );
        replies.insert(
            region_b.id.as_str().to_owned(),
            CloudReply::Fail(AppError::timeout("singapore timed out")),
        );
        replies.insert(
            other_provider.id.as_str().to_owned(),
            CloudReply::Text("From Soniox backup".to_owned()),
        );
    }

    h.runtime.configure(make_setup_with_clouds(
        region_a.id.as_str(),
        &[region_b.id.as_str(), other_provider.id.as_str()],
        false,
        vec![region_a.clone(), region_b.clone(), other_provider.clone()],
    ));
    wait_created(
        &h.created_rx,
        &[
            region_a.id.as_str(),
            region_b.id.as_str(),
            other_provider.id.as_str(),
        ],
    );

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["From Soniox backup"]);
    assert_eq!(
        *h.cloud_calls.lock().unwrap(),
        [
            region_a.id.as_str(),
            region_b.id.as_str(),
            other_provider.id.as_str(),
        ]
    );
}
