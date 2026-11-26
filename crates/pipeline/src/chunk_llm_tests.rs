use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use dictation_api::LlmEngine;
use dictation_types::{
    AppResult, AsrOptions, CancelToken, Languages, LlmCaps, LlmChunk, LlmRequest, ProviderId,
    TokenUsage, TranscriptId, TranscriptSegment,
};

use super::*;
use crate::text_chunks::{process_for_retranscribe, split_for_llm};
use crate::{CorrectionTuning, PipelineConfig};

struct EchoTransformLlm {
    calls: Mutex<Vec<String>>,
    gate: Option<Arc<(Mutex<usize>, Condvar)>>,
}

impl EchoTransformLlm {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            gate: None,
        }
    }

    fn notifying(counter: Arc<(Mutex<usize>, Condvar)>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            gate: Some(counter),
        }
    }

    fn recorded_inputs(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl LlmEngine for EchoTransformLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new("test-chunk-llm")
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, false)
    }

    fn complete(
        &self,
        request: LlmRequest,
    ) -> AppResult<Box<dyn Iterator<Item = AppResult<LlmChunk>> + Send>> {
        let user_text = request
            .messages
            .last()
            .map(|m| m.content.clone())
            .unwrap_or_default();
        self.calls.lock().unwrap().push(user_text.clone());
        if let Some(gate) = &self.gate {
            let (lock, cvar) = &**gate;
            let mut count = lock.lock().unwrap();
            *count += 1;
            cvar.notify_all();
        }
        let corrected = user_text.replace("teh", "the");
        let chunk = LlmChunk {
            delta: corrected,
            is_final: true,
            usage: Some(TokenUsage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
            }),
            truncated: false,
        };
        Ok(Box::new(std::iter::once(Ok(chunk))))
    }
}

#[test]
fn split_for_llm_prefers_sentence_then_clause_then_hard_boundaries() {
    assert_eq!(
        split_for_llm("Short sentence.", 50),
        vec!["Short sentence."]
    );

    let chinese = "第一句话讲完了。第二句话也讲完了。第三句话收尾。";
    let chunks = split_for_llm(chinese, 16);
    assert_eq!(
        chunks,
        vec!["第一句话讲完了。", "第二句话也讲完了。第三句话收尾。"]
    );

    let clause_only = "前半段没有句号，只有逗号，继续往后说";
    let clause_chunks = split_for_llm(clause_only, 10);
    assert_eq!(
        clause_chunks,
        vec!["前半段没有句号，", "只有逗号，继续往后说"]
    );

    let unpunctuated = "甲乙丙丁戊己庚辛壬癸";
    assert_eq!(
        split_for_llm(unpunctuated, 4),
        vec!["甲乙丙丁", "戊己庚辛", "壬癸"]
    );

    assert_eq!(
        split_for_llm("Value is 3.14 today. Next line.", 21),
        vec!["Value is 3.14 today.", "Next line."]
    );
    assert_eq!(
        split_for_llm("他说：“明天见。”然后走了。", 10),
        vec!["他说：“明天见。”", "然后走了。"]
    );
}

#[test]
fn short_trailing_chunk_after_long_prefix_is_not_skipped() {
    let llm: Arc<dyn LlmEngine> = Arc::new(EchoTransformLlm::new());
    let tuning = CorrectionTuning {
        timeout_ms: 5_000,
        max_change_ratio: 1.0,
        skip_under_chars: 10,
        max_chunk_chars: 25,
    };
    let corr = CorrectionRequest::new("Fix typos.", tuning);
    let segments = vec![TranscriptSegment {
        text: "Fix teh opening sentence. teh".to_owned(),
        start_ms: 0,
        end_ms: 1000,
        language: None,
        confidence: None,
        is_final: true,
    }];
    let out = process_for_retranscribe(
        &segments,
        &AsrOptions::new(Languages::parse("en").unwrap()),
        None,
        None,
        &[],
        Some(&llm),
        Some(&corr),
        None,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(out.final_text, "Fix the opening sentence. the");
}

#[test]
fn incremental_llm_processes_first_segment_while_recording_and_emits_notice_only_after_processing()
{
    let counter = Arc::new((Mutex::new(0usize), Condvar::new()));
    let llm = Arc::new(EchoTransformLlm::notifying(Arc::clone(&counter)));
    let events: Arc<Mutex<Vec<PipelineEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let listener_events = Arc::clone(&events);
    let listener: Arc<PipelineListener> = Arc::new(move |event| {
        listener_events.lock().unwrap().push(event.clone());
    });

    let mut tuning = PipelineConfig::bundled().unwrap().correction;
    tuning.max_chunk_chars = 80;
    let req = CorrectionRequest::new("Fix typos.", tuning);
    let (worker, sender) = IncrementalLlm::start(
        TranscriptId::new("inc-1"),
        Arc::clone(&llm) as Arc<dyn LlmEngine>,
        IncrementalKind::Correction(req),
        AsrOptions::new(Languages::parse("en").unwrap()),
        Vec::new(),
        CancelToken::new(),
        Some(listener),
    );

    sender.push(Vec::new(), "Fix teh first piece.".to_owned());
    let (lock, cvar) = &*counter;
    let mut guard = lock.lock().unwrap();
    while *guard < 1 {
        let (next, timeout) = cvar.wait_timeout(guard, Duration::from_secs(2)).unwrap();
        assert!(!timeout.timed_out(), "segment 1 must run before stop");
        guard = next;
    }
    drop(guard);

    assert!(events.lock().unwrap().is_empty());

    worker.enter_processing();
    sender.push(Vec::new(), "Fix teh second piece.".to_owned());
    drop(sender);

    let outcome = worker.finish().unwrap();
    assert!(outcome.corrected);
    assert_eq!(outcome.text, "Fix the first piece. Fix the second piece.");
    assert_eq!(
        outcome.token_usage,
        Some(TokenUsage {
            prompt_tokens: 20,
            completion_tokens: 10,
            total_tokens: 30,
        })
    );
    assert_eq!(
        llm.recorded_inputs(),
        vec!["Fix teh first piece.", "Fix teh second piece."]
    );
    assert_eq!(events.lock().unwrap().len(), 1);
}

#[test]
fn process_for_retranscribe_chunks_long_text_and_joins_corrected_output() {
    let llm: Arc<dyn LlmEngine> = Arc::new(EchoTransformLlm::new());
    let tuning = CorrectionTuning {
        timeout_ms: 5_000,
        max_change_ratio: 0.4,
        skip_under_chars: 4,
        max_chunk_chars: 25,
    };
    let corr = CorrectionRequest::new("Fix typos.", tuning);
    let segments = vec![TranscriptSegment {
        text: "Fix teh first part. Fix teh second part.".to_owned(),
        start_ms: 0,
        end_ms: 1000,
        language: None,
        confidence: None,
        is_final: true,
    }];
    let out = process_for_retranscribe(
        &segments,
        &AsrOptions::new(Languages::parse("en").unwrap()),
        None,
        None,
        &[],
        Some(&llm),
        Some(&corr),
        None,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(out.raw_text, "Fix teh first part. Fix teh second part.");
    assert_eq!(out.final_text, "Fix the first part. Fix the second part.");
    assert!(out.llm_ms.is_some());
}
