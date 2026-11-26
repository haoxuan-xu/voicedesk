use std::hash::{BuildHasher, Hasher, RandomState};
use std::io;

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::session::SeqState;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use llm_local::wire::{AvailabilityReply, CompleteRequest, WireError, WireTokenUsage};
use llm_local::{RenderOptions, RenderedChatPrompt, render_chat_prompt_with_prefix};

use crate::args::HelperConfig;
use crate::model::{LoadedModel, Unavailable, load_model};
use crate::prefix_cache::{ContextPrefixMemory, PrefixCache, PrefixPlan};
use crate::utf8::Utf8StreamDecoder;

pub(crate) struct CompleteOutcome {
    pub usage: WireTokenUsage,
    pub truncated: bool,
}

pub(crate) enum CompleteError {
    Wire(WireError),
    Io(io::Error),
}

pub(crate) struct LlamaRunner {
    config: HelperConfig,
    loaded: Option<LoadedModel>,
    prefix_cache: PrefixCache<LlamaToken, SeqState>,
}

impl LlamaRunner {
    pub(crate) fn new(config: HelperConfig) -> Self {
        Self {
            config,
            loaded: None,
            prefix_cache: PrefixCache::default(),
        }
    }

    pub(crate) fn check_availability(&mut self) -> AvailabilityReply {
        match self.ensure_loaded() {
            Ok(_) => AvailabilityReply::available(),
            Err(unavailable) => {
                AvailabilityReply::unavailable(unavailable.reason, Some(unavailable.detail))
            }
        }
    }

    pub(crate) fn complete(
        &mut self,
        req: &CompleteRequest,
        on_chunk: &mut impl FnMut(&str) -> io::Result<()>,
    ) -> Result<CompleteOutcome, CompleteError> {
        let result = self.complete_inner(req, on_chunk);
        if result.is_err() {
            if let Some(loaded) = self.loaded.as_mut() {
                let mut mem = ContextPrefixMemory(&mut loaded.ctx);
                self.prefix_cache.finish_aborted(&mut mem);
            } else {
                self.prefix_cache.reset();
            }
        }
        result
    }

    fn complete_inner(
        &mut self,
        req: &CompleteRequest,
        on_chunk: &mut impl FnMut(&str) -> io::Result<()>,
    ) -> Result<CompleteOutcome, CompleteError> {
        let rendered = validate_and_render(req, &self.config).map_err(CompleteError::Wire)?;
        let config = self.config.clone();
        self.ensure_loaded()
            .map_err(|unavail| CompleteError::Wire(unavail.into_wire_error()))?;
        let loaded = self
            .loaded
            .as_mut()
            .expect("model was just loaded or already present");

        let vocab = loaded.model.vocab();
        let prompt_tokens = vocab.tokenize(rendered.prompt.as_bytes(), false, true);
        if prompt_tokens.is_empty() {
            return Err(CompleteError::Wire(llm_engine_error(
                "formatted prompt produced zero tokens".to_owned(),
            )));
        }

        let ctx_limit = loaded.ctx.n_ctx();
        let prompt_len = u32::try_from(prompt_tokens.len()).unwrap_or(u32::MAX);
        if prompt_len >= ctx_limit {
            return Err(CompleteError::Wire(llm_engine_error(format!(
                "prompt uses {prompt_len} tokens, exceeding context length {ctx_limit}"
            ))));
        }

        let candidate_prefix = rendered
            .system_prefix
            .as_deref()
            .map(|prefix| vocab.tokenize(prefix.as_bytes(), false, true));
        let mut mem = ContextPrefixMemory(&mut loaded.ctx);
        let plan = self
            .prefix_cache
            .prepare(&mut mem, &prompt_tokens, candidate_prefix.as_deref());
        let active_prefix = match plan {
            PrefixPlan::ReuseFrom(len) | PrefixPlan::EvaluateAndCapture(len) => {
                Some(&prompt_tokens[..len])
            }
            PrefixPlan::EvaluateFull => None,
        };

        let outcome = run_completion(
            &mut self.prefix_cache,
            &mut loaded.ctx,
            &loaded.model,
            &prompt_tokens,
            plan,
            req,
            &config,
            on_chunk,
        )?;

        let mut mem = ContextPrefixMemory(&mut loaded.ctx);
        self.prefix_cache.finish_ok(&mut mem, active_prefix);
        Ok(outcome)
    }

    fn ensure_loaded(&mut self) -> Result<&mut LoadedModel, Unavailable> {
        if self.loaded.is_none() {
            let loaded = load_model(&self.config)?;
            self.loaded = Some(loaded);
            self.prefix_cache.reset();
        }
        Ok(self
            .loaded
            .as_mut()
            .expect("model was just loaded or already present"))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_completion(
    prefix_cache: &mut PrefixCache<LlamaToken, SeqState>,
    ctx: &mut LlamaContext<'static>,
    model: &llama_cpp_2::model::LlamaModel,
    prompt_tokens: &[LlamaToken],
    plan: PrefixPlan,
    req: &CompleteRequest,
    config: &HelperConfig,
    on_chunk: &mut impl FnMut(&str) -> io::Result<()>,
) -> Result<CompleteOutcome, CompleteError> {
    let vocab = model.vocab();
    let ctx_limit = ctx.n_ctx();
    let prompt_len = u32::try_from(prompt_tokens.len()).unwrap_or(u32::MAX);

    match plan {
        PrefixPlan::ReuseFrom(prefix_len) => {
            eval_prompt_slice(ctx, &prompt_tokens[prefix_len..], prefix_len, true)?;
        }
        PrefixPlan::EvaluateAndCapture(prefix_len) => {
            eval_prompt_slice(ctx, &prompt_tokens[..prefix_len], 0, false)?;
            let mem = ContextPrefixMemory(ctx);
            prefix_cache.after_prefix_evaluated(&mem, &prompt_tokens[..prefix_len]);
            eval_prompt_slice(ctx, &prompt_tokens[prefix_len..], prefix_len, true)?;
        }
        PrefixPlan::EvaluateFull => {
            eval_prompt_slice(ctx, prompt_tokens, 0, true)?;
        }
    }

    let mut pos = i32::try_from(prompt_tokens.len()).map_err(|_| {
        CompleteError::Wire(llm_engine_error(
            "prompt position overflowed engine limits".to_owned(),
        ))
    })?;

    let remaining_ctx = ctx_limit - prompt_len;
    let max_new = req
        .max_tokens
        .or(config.max_tokens)
        .map_or(remaining_ctx, |limit| limit.min(remaining_ctx));
    let stream_chunks = req.stream != Some(false);

    let mut sampler = make_sampler(model.n_vocab(), req.temperature, config);
    let mut step_batch = LlamaBatch::new(1, 1);
    let mut piece_bytes = Vec::new();
    let mut utf8 = Utf8StreamDecoder::default();
    let mut buffered = String::new();
    let mut completion_tokens: u32 = 0;
    let mut stopped_by_eog = false;

    for step in 0..max_new {
        let token = sampler.sample(ctx, -1);
        sampler.accept(token);
        if vocab.is_eog(token) {
            stopped_by_eog = true;
            break;
        }
        completion_tokens = completion_tokens.saturating_add(1);

        piece_bytes.clear();
        vocab.token_to_piece_into(token, &mut piece_bytes, false, None);
        let piece = utf8.push(&piece_bytes);
        if !piece.is_empty() {
            if stream_chunks {
                on_chunk(&piece).map_err(CompleteError::Io)?;
            } else {
                buffered.push_str(&piece);
            }
        }

        if step + 1 == max_new {
            break;
        }

        step_batch.clear();
        step_batch.add(token, pos, &[0], true).map_err(|err| {
            CompleteError::Wire(llm_engine_error(format!(
                "failed to queue generated token: {err}"
            )))
        })?;
        ctx.decode(&mut step_batch).map_err(|err| {
            CompleteError::Wire(llm_engine_error(format!(
                "failed to decode generated token: {err}"
            )))
        })?;
        pos = pos.checked_add(1).ok_or_else(|| {
            CompleteError::Wire(llm_engine_error(
                "generation position overflowed engine limits".to_owned(),
            ))
        })?;
    }

    let tail = utf8.finish();
    if !tail.is_empty() {
        if stream_chunks {
            on_chunk(&tail).map_err(CompleteError::Io)?;
        } else {
            buffered.push_str(&tail);
        }
    }
    if !stream_chunks && !buffered.is_empty() {
        on_chunk(&buffered).map_err(CompleteError::Io)?;
    }

    Ok(CompleteOutcome {
        usage: WireTokenUsage {
            prompt_tokens: prompt_len,
            completion_tokens,
            total_tokens: Some(prompt_len.saturating_add(completion_tokens)),
        },
        truncated: !stopped_by_eog,
    })
}

fn eval_prompt_slice(
    ctx: &mut LlamaContext<'static>,
    tokens: &[LlamaToken],
    start_pos: usize,
    request_last_logits: bool,
) -> Result<(), CompleteError> {
    if tokens.is_empty() {
        return Ok(());
    }
    let batch_cap = usize::try_from(ctx.n_batch().max(1)).unwrap_or(1);
    let mut prompt_batch = LlamaBatch::new(batch_cap.min(tokens.len()), 1);
    let last_index = tokens.len() - 1;
    let mut pos = i32::try_from(start_pos).map_err(|_| {
        CompleteError::Wire(llm_engine_error(
            "prompt position overflowed engine limits".to_owned(),
        ))
    })?;
    let mut offset = 0usize;

    for chunk in tokens.chunks(batch_cap) {
        prompt_batch.clear();
        for token in chunk {
            let is_last = request_last_logits && offset == last_index;
            prompt_batch
                .add(*token, pos, &[0], is_last)
                .map_err(|err| {
                    CompleteError::Wire(llm_engine_error(format!(
                        "failed to queue prompt token: {err}"
                    )))
                })?;
            pos = pos.checked_add(1).ok_or_else(|| {
                CompleteError::Wire(llm_engine_error(
                    "prompt position overflowed engine limits".to_owned(),
                ))
            })?;
            offset += 1;
        }
        ctx.decode(&mut prompt_batch).map_err(|err| {
            CompleteError::Wire(llm_engine_error(format!(
                "failed to evaluate prompt: {err}"
            )))
        })?;
    }
    Ok(())
}

fn validate_and_render(
    req: &CompleteRequest,
    config: &HelperConfig,
) -> Result<RenderedChatPrompt, WireError> {
    if let Some(temperature) = req.temperature
        && (!temperature.is_finite() || temperature < 0.0)
    {
        return Err(validation_error(
            "temperature must be a finite non-negative number".to_owned(),
        ));
    }
    if req.max_tokens == Some(0) {
        return Err(validation_error(
            "maxTokens must be greater than zero".to_owned(),
        ));
    }
    render_chat_prompt_with_prefix(
        config.family,
        &req.messages,
        RenderOptions {
            disable_thinking: config.disable_thinking,
        },
    )
    .map_err(validation_error)
}

fn random_seed() -> u32 {
    let value = RandomState::new().build_hasher().finish();
    (value ^ (value >> u32::BITS)) as u32
}

fn make_sampler(
    n_vocab: i32,
    request_temperature: Option<f32>,
    config: &HelperConfig,
) -> LlamaSampler {
    if request_temperature == Some(0.0) {
        return LlamaSampler::chain([LlamaSampler::greedy()], true);
    }
    let effective_temp = request_temperature.or(config.temperature);
    match effective_temp {
        None | Some(0.0) => LlamaSampler::chain([LlamaSampler::greedy()], true),
        Some(temp) => {
            let mut chain = Vec::new();
            let rep = config.repetition_penalty.unwrap_or(1.0);
            let pres = config.presence_penalty.unwrap_or(0.0);
            if let Some(last_n) = config.penalty_last_n
                && ((rep - 1.0).abs() > f32::EPSILON || pres.abs() > f32::EPSILON)
            {
                chain.push(LlamaSampler::penalties(n_vocab, last_n, rep, 0.0, pres));
            }
            if let Some(top_k) = config.top_k
                && top_k > 0
            {
                chain.push(LlamaSampler::top_k(top_k));
            }
            if let Some(top_p) = config.top_p
                && top_p < 1.0
            {
                chain.push(LlamaSampler::top_p(top_p, 1));
            }
            let seed = config.seed.unwrap_or_else(random_seed);
            chain.push(LlamaSampler::temp(temp));
            chain.push(LlamaSampler::dist(seed));
            LlamaSampler::chain(chain, true)
        }
    }
}

pub(crate) fn validation_error(message: String) -> WireError {
    WireError {
        kind: "validation".to_owned(),
        message,
        retryable: Some(false),
    }
}

fn llm_engine_error(message: String) -> WireError {
    WireError {
        kind: "llmEngine".to_owned(),
        message,
        retryable: Some(false),
    }
}
