//! Task lifecycle state and sentence accumulator for a duplex task WebSocket ASR protocol.

use dictation_types::{
    AppError, AppResult, AsrOptions, Languages, RequestRoute, StageTimings, TokenUsage, Transcript,
    TranscriptId, TranscriptSegment,
};
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message};

use crate::config::CloudAsrConfig;
use crate::model_facts::{AudioEncoding, CloudModelSpec};
use crate::protocol::{
    CloseOutcome, ConnectionPlan, ServerEvent, StreamProtocol, trim_outer_whitespace,
};
use crate::task_duplex_wire::{
    ParsedTaskEvent, WireSentence, WireUsage, build_finish_task_json, build_run_task_json,
    generate_task_id, parse_server_event,
};
use crate::transport::AuthScheme;

#[derive(Debug, Clone, PartialEq, Eq)]
struct SentenceEntry {
    sentence_id: Option<u64>,
    text: String,
    start_ms: u64,
    end_ms: u64,
}

pub(crate) struct TaskDuplexProtocol {
    endpoint: String,
    task_id: String,
    run_task_json: String,
    task_started: bool,
    final_sentences: Vec<SentenceEntry>,
    provisional_sentence: Option<SentenceEntry>,
    token_usage: Option<TokenUsage>,
    finalized: bool,
    stream_finished: bool,
    revision: u64,
}

impl TaskDuplexProtocol {
    pub(crate) fn new(
        spec: &CloudModelSpec,
        config: &CloudAsrConfig,
        opts: &AsrOptions,
    ) -> AppResult<Self> {
        if spec.audio_encoding != AudioEncoding::PcmS16Le {
            return Err(AppError::validation(format!(
                "task-duplex-ws does not support audioFormat '{}'",
                spec.audio_encoding.as_str()
            )));
        }
        let task_id = generate_task_id()?;
        let run_task_json = build_run_task_json(spec, config, opts, &task_id)?;
        Ok(Self {
            endpoint: spec.endpoint.clone(),
            task_id,
            run_task_json,
            task_started: false,
            final_sentences: Vec::new(),
            provisional_sentence: None,
            token_usage: None,
            finalized: false,
            stream_finished: false,
            revision: 0,
        })
    }

    fn record_usage(&mut self, usage: Option<&WireUsage>) {
        let Some(usage) = usage else {
            return;
        };
        if usage.input_tokens.is_none() && usage.output_tokens.is_none() {
            return;
        }
        let prompt_tokens = usage.input_tokens.unwrap_or(0);
        let completion_tokens = usage.output_tokens.unwrap_or(0);
        let total_tokens = usage
            .total_tokens
            .unwrap_or_else(|| prompt_tokens.saturating_add(completion_tokens));
        self.token_usage = Some(TokenUsage {
            prompt_tokens,
            completion_tokens,
            total_tokens,
        });
    }

    fn apply_sentence(&mut self, sentence: WireSentence) {
        if sentence.heartbeat.unwrap_or(false) {
            return;
        }

        let start_ms = non_negative_ms(sentence.begin_time).unwrap_or(0);
        let max_word_end_ms = sentence
            .words
            .iter()
            .filter_map(|word| non_negative_ms(word.end_time))
            .max();
        let end_ms = non_negative_ms(sentence.end_time)
            .or(max_word_end_ms)
            .unwrap_or(start_ms)
            .max(start_ms);

        let entry = (!sentence.text.trim().is_empty()).then_some(SentenceEntry {
            sentence_id: sentence.sentence_id,
            text: sentence.text,
            start_ms,
            end_ms,
        });
        let mut changed = false;

        if sentence.sentence_end.unwrap_or(false) {
            if self.provisional_sentence.take().is_some() {
                changed = true;
            }
            if let Some(entry) = entry {
                if let Some(id) = entry.sentence_id
                    && id > 0
                    && let Some(existing) = self
                        .final_sentences
                        .iter_mut()
                        .find(|other| other.sentence_id == Some(id))
                {
                    if *existing != entry {
                        *existing = entry;
                        changed = true;
                    }
                } else {
                    self.final_sentences.push(entry);
                    changed = true;
                }
            }
        } else if entry != self.provisional_sentence {
            self.provisional_sentence = entry;
            changed = true;
        }

        if changed {
            self.revision = self.revision.saturating_add(1);
        }
    }
}

impl StreamProtocol for TaskDuplexProtocol {
    fn connection_plan(&self) -> AppResult<ConnectionPlan> {
        Ok(ConnectionPlan {
            url: self.endpoint.clone(),
            auth_scheme: AuthScheme::Bearer,
            start_message: Some(Message::Text(self.run_task_json.clone().into())),
            wait_for_ready: true,
        })
    }

    fn is_ready(&self) -> bool {
        self.task_started
    }

    fn keepalive_message(&self) -> Option<Message> {
        Some(Message::Ping(Vec::new().into()))
    }

    fn begin_finalize(&mut self) -> AppResult<Message> {
        Ok(Message::Text(build_finish_task_json(&self.task_id).into()))
    }

    fn handle_text(&mut self, text: &str) -> AppResult<ServerEvent> {
        match parse_server_event(text)? {
            ParsedTaskEvent::TaskStarted => {
                self.task_started = true;
                Ok(ServerEvent::Continue)
            }
            ParsedTaskEvent::ResultGenerated { sentence, usage } => {
                self.record_usage(usage.as_ref());
                if let Some(sentence) = sentence {
                    self.apply_sentence(sentence);
                }
                Ok(ServerEvent::Continue)
            }
            ParsedTaskEvent::TaskFinished { usage } => {
                self.record_usage(usage.as_ref());
                self.stream_finished = true;
                self.finalized = true;
                if self.provisional_sentence.take().is_some() {
                    self.revision = self.revision.saturating_add(1);
                }
                Ok(ServerEvent::Finished)
            }
            ParsedTaskEvent::TaskFailed(err) => Ok(ServerEvent::Error(err)),
            ParsedTaskEvent::Ignored => Ok(ServerEvent::Continue),
        }
    }

    fn handle_close(&mut self, _frame: Option<&CloseFrame>, finalizing: bool) -> CloseOutcome {
        if finalizing && self.finalized {
            return CloseOutcome::Finished;
        }
        let message = if !self.task_started {
            "remote recognition stream closed before task started"
        } else if finalizing {
            "remote recognition stream closed before finalizing"
        } else {
            "remote recognition stream closed unexpectedly"
        };
        CloseOutcome::Error(AppError::network(message))
    }

    fn is_finalized(&self) -> bool {
        self.finalized
    }

    fn is_stream_finished(&self) -> bool {
        self.stream_finished
    }

    fn revision(&self) -> u64 {
        self.revision
    }

    fn build_transcript(
        &self,
        id: TranscriptId,
        languages: Languages,
        audio_duration_ms: u64,
        route: RequestRoute,
        timings: StageTimings,
        is_partial: bool,
    ) -> AppResult<Transcript> {
        let mut items: Vec<(SentenceEntry, bool)> = self
            .final_sentences
            .iter()
            .cloned()
            .map(|sentence| (sentence, true))
            .collect();
        if is_partial && let Some(sentence) = &self.provisional_sentence {
            items.push((sentence.clone(), false));
        }

        trim_outer_whitespace(&mut items, |(entry, _)| &mut entry.text);

        let mut raw_text = String::new();
        let mut segments = Vec::with_capacity(items.len());
        for (entry, is_final) in items {
            raw_text.push_str(&entry.text);
            let segment = TranscriptSegment::new(entry.text, entry.start_ms, entry.end_ms)?
                .with_final(is_final);
            segments.push(segment);
        }

        let mut transcript = if is_partial {
            Transcript::partial(id, raw_text, languages)
        } else {
            Transcript::new(id, raw_text, languages)
        };
        transcript.segments = segments;
        transcript.audio_duration_ms = audio_duration_ms;
        transcript.timings = timings;
        transcript.token_usage = self.token_usage;
        transcript.add_route(route);
        Ok(transcript)
    }
}

fn non_negative_ms(value: Option<i64>) -> Option<u64> {
    value.and_then(|ms| u64::try_from(ms).ok())
}
