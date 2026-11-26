mod support;

use dictation_types::{ChineseScript, InsertMethod};
use pipeline::DictationState;
use support::live::{RecordingInjector, live_request};
use support::stepped::{CUT_SAMPLE, SILENCE_SAMPLE, SPEECH_SAMPLE, stepped_pipeline_with};
use support::{heard, wait_until};

#[test]
fn live_rewrites_pending_and_never_deletes_committed_stable_text() {
    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![
            (heard("First.", "en"), None),
            (heard("second draft", "en"), None),
            (heard("second revised", "en"), None),
            (heard("second revised", "en"), None),
            (heard("second final.", "en"), None),
            (heard("third", "en"), None),
            (heard("and done.", "en"), None),
        ],
        injector,
        None,
        true,
    );

    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);
    assert_eq!(h.pipeline.state(), DictationState::Recording);
    assert_eq!(state.lock().unwrap().screen, "First.");

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);
    assert_eq!(state.lock().unwrap().screen, "First. second draft");

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 3);
    assert_eq!(state.lock().unwrap().screen, "First. second revised");

    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| *h.calls.lock().unwrap() == 4);
    assert_eq!(state.lock().unwrap().replace_calls.len(), 3);

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 4);
    assert_eq!(state.lock().unwrap().screen, "First. second final.");

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 5);
    assert_eq!(state.lock().unwrap().screen, "First. second final. third");

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    let outcome = h.pipeline.finish().unwrap();

    let final_text = outcome.transcript.final_text.as_deref().unwrap();
    assert_eq!(final_text, "First. second final. third and done.");
    assert_eq!(
        outcome.insert.as_ref().map(|i| i.method_used),
        Some(InsertMethod::SimulatedTyping)
    );

    let state = state.lock().unwrap();
    assert_eq!(state.screen, final_text);
    assert!(state.insert_calls.is_empty());
    assert_eq!(
        state.replace_calls,
        vec![
            (String::new(), "First.".to_owned()),
            (String::new(), " second draft".to_owned()),
            (" second draft".to_owned(), " second revised".to_owned()),
            (" second revised".to_owned(), " second final.".to_owned()),
            (String::new(), " third".to_owned()),
            (" third".to_owned(), " third and done.".to_owned()),
        ]
    );
}

#[test]
fn live_types_at_cursor_even_without_a_pipeline_listener() {
    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![
            (heard("draft", "en"), None),
            (heard("complete", "en"), None),
        ],
        injector,
        None,
        false,
    );

    h.pipeline.start(live_request("en", true)).unwrap();
    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("draft complete")
    );
    let state = state.lock().unwrap();
    assert_eq!(state.screen, "draft complete");
    assert_eq!(
        state.replace_calls,
        vec![
            (String::new(), "draft".to_owned()),
            ("draft".to_owned(), "draft complete".to_owned()),
        ]
    );
}

#[test]
fn live_reconciles_cleaned_final_text_and_clears_stale_pending_on_finish() {
    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![
            (heard("uh, 软件", "zh"), None),
            (heard("开发", "zh"), None),
            (heard("uh，完成。", "zh"), None),
        ],
        injector,
        None,
        true,
    );
    let mut req = live_request("zh", true);
    req.chinese_script = Some(ChineseScript::TraditionalTaiwan);
    h.pipeline.start(req).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);
    assert_eq!(state.lock().unwrap().screen, "軟件開發");

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("軟件開發完成。")
    );
    let state = state.lock().unwrap();
    assert_eq!(state.screen, "軟件開發完成。");
    assert_eq!(
        state.replace_calls,
        vec![
            (String::new(), "軟件".to_owned()),
            (String::new(), "開發".to_owned()),
            ("開發".to_owned(), "開發完成。".to_owned()),
        ]
    );

    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![
            (heard("Keep this.", "en"), None),
            (heard("tentative", "en"), None),
            (heard("uh", "en"), None),
        ],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);
    assert_eq!(state.lock().unwrap().screen, "Keep this. tentative");

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 3);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(outcome.transcript.final_text.as_deref(), Some("Keep this."));
    let state = state.lock().unwrap();
    assert_eq!(state.screen, "Keep this.");
    assert_eq!(
        state.replace_calls,
        vec![
            (String::new(), "Keep this.".to_owned()),
            (String::new(), " tentative".to_owned()),
            (" tentative".to_owned(), String::new()),
        ]
    );

    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![(heard("draft", "en"), None), (heard("uh", "en"), None)],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);
    assert_eq!(state.lock().unwrap().screen, "draft");

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(outcome.transcript.final_text.as_deref(), Some(""));
    assert!(outcome.insert.is_none());
    let state = state.lock().unwrap();
    assert_eq!(state.screen, "");
    assert_eq!(
        state.replace_calls,
        vec![
            (String::new(), "draft".to_owned()),
            ("draft".to_owned(), String::new()),
        ]
    );
}
