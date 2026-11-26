//! Explicit chat-prompt renderers selected by catalog model family.
//!
//! Avoids heuristic template detection in the native inference library, which misclassifies
//! templates that share token prefixes and cannot toggle thinking blocks.

use std::fmt;
use std::str::FromStr;

use dictation_types::{AppError, AppResult};

use crate::wire::{WireMessage, WireRole};

/// Known local language-model prompt template families declared in `model-catalog.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChatTemplateFamily {
    /// Translation family using `<｜hy_*｜>` conversation markers.
    HyMt2,
    /// ChatML family with explicit `<think>` assistant prefix control.
    Qwen35,
}

impl ChatTemplateFamily {
    pub const ALL: [Self; 2] = [Self::HyMt2, Self::Qwen35];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::HyMt2 => "hy-mt2",
            Self::Qwen35 => "qwen3.5",
        }
    }

    /// Whether this model family supports an explicit thinking-mode toggle in its prompt template.
    pub fn supports_thinking_toggle(self) -> bool {
        matches!(self, Self::Qwen35)
    }
}

impl fmt::Display for ChatTemplateFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ChatTemplateFamily {
    type Err = AppError;

    fn from_str(raw: &str) -> AppResult<Self> {
        let wanted = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|family| family.as_str() == wanted)
            .ok_or_else(|| AppError::unsupported(format!("unknown local LLM family '{raw}'")))
    }
}

/// Per-model rendering controls resolved from catalog settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderOptions {
    /// Prefills an empty thinking block for families that otherwise enter chain-of-thought mode.
    pub disable_thinking: bool,
}

const HY_BOS: &str = "<\u{FF5C}hy_begin\u{2581}of\u{2581}sentence\u{FF5C}>";
const HY_SYSTEM_END: &str = "<\u{FF5C}hy_place\u{2581}holder\u{2581}no\u{2581}3\u{FF5C}>";
const HY_USER: &str = "<\u{FF5C}hy_User\u{FF5C}>";
const HY_ASSISTANT: &str = "<\u{FF5C}hy_Assistant\u{FF5C}>";
const HY_ASSISTANT_END: &str = "<\u{FF5C}hy_place\u{2581}holder\u{2581}no\u{2581}2\u{FF5C}>";

const IM_START: &str = "<|im_start|>";
const IM_END: &str = "<|im_end|>";
const THINK_OPEN: &str = "<think>\n";
const THINK_DISABLED_PREFIX: &str = "<think>\n\n</think>\n\n";

/// Rendered prompt together with the reusable system-message prefix when one exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedChatPrompt {
    pub prompt: String,
    /// Exact leading substring covering the initial system message up to a special-token
    /// boundary so the next user message cannot merge across it during tokenization.
    pub system_prefix: Option<String>,
}

/// Renders `messages` into a generation prompt strictly following `family`'s built-in template.
pub fn render_chat_prompt(
    family: ChatTemplateFamily,
    messages: &[WireMessage],
    options: RenderOptions,
) -> Result<String, String> {
    render_chat_prompt_with_prefix(family, messages, options).map(|rendered| rendered.prompt)
}

/// Renders `messages` following `family`'s built-in template and returns the cacheable system
/// prompt prefix whenever the conversation starts with a system message.
pub fn render_chat_prompt_with_prefix(
    family: ChatTemplateFamily,
    messages: &[WireMessage],
    options: RenderOptions,
) -> Result<RenderedChatPrompt, String> {
    let Some(last) = messages.last() else {
        return Err("messages must not be empty".to_owned());
    };
    if last.role != WireRole::User {
        return Err("the last message must have role 'user'".to_owned());
    }
    for (index, msg) in messages.iter().enumerate() {
        if msg.content.contains('\0') {
            return Err("message content must not contain NUL bytes".to_owned());
        }
        if msg.role == WireRole::System && index > 0 {
            return Err("system message must be the first message".to_owned());
        }
    }

    let rendered = match family {
        ChatTemplateFamily::HyMt2 => render_hy_mt2(messages),
        ChatTemplateFamily::Qwen35 => render_qwen35(messages, options.disable_thinking),
    };
    Ok(rendered)
}

fn render_hy_mt2(messages: &[WireMessage]) -> RenderedChatPrompt {
    let mut out = String::new();
    out.push_str(HY_BOS);
    let mut system_prefix = None;
    let rest = if let Some(first) = messages.first()
        && first.role == WireRole::System
    {
        out.push_str(&first.content);
        out.push_str(HY_SYSTEM_END);
        system_prefix = Some(out.clone());
        &messages[1..]
    } else {
        messages
    };
    for msg in rest {
        match msg.role {
            WireRole::User => {
                out.push_str(HY_USER);
                out.push_str(&msg.content);
            }
            WireRole::Assistant => {
                out.push_str(HY_ASSISTANT);
                out.push_str(&msg.content);
                out.push_str(HY_ASSISTANT_END);
            }
            WireRole::System => unreachable!("validated above"),
        }
    }
    out.push_str(HY_ASSISTANT);
    RenderedChatPrompt {
        prompt: out,
        system_prefix,
    }
}

fn render_qwen35(messages: &[WireMessage], disable_thinking: bool) -> RenderedChatPrompt {
    let mut out = String::new();
    let mut system_prefix = None;
    let rest = if let Some(first) = messages.first()
        && first.role == WireRole::System
    {
        out.push_str(IM_START);
        out.push_str("system\n");
        out.push_str(first.content.trim());
        out.push_str(IM_END);
        out.push('\n');
        system_prefix = Some(out.clone());
        &messages[1..]
    } else {
        messages
    };
    for msg in rest {
        let role = match msg.role {
            WireRole::User => "user",
            WireRole::Assistant => "assistant",
            WireRole::System => unreachable!("validated above"),
        };
        out.push_str(IM_START);
        out.push_str(role);
        out.push('\n');
        out.push_str(msg.content.trim());
        out.push_str(IM_END);
        out.push('\n');
    }
    out.push_str(IM_START);
    out.push_str("assistant\n");
    if disable_thinking {
        out.push_str(THINK_DISABLED_PREFIX);
    } else {
        out.push_str(THINK_OPEN);
    }
    RenderedChatPrompt {
        prompt: out,
        system_prefix,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: WireRole, content: &str) -> WireMessage {
        WireMessage {
            role,
            content: content.to_owned(),
        }
    }

    #[test]
    fn family_round_trips_case_insensitively_and_rejects_unknown_names() {
        for family in ChatTemplateFamily::ALL {
            assert_eq!(
                family.as_str().parse::<ChatTemplateFamily>().unwrap(),
                family
            );
            assert_eq!(
                family
                    .as_str()
                    .to_uppercase()
                    .parse::<ChatTemplateFamily>()
                    .unwrap(),
                family
            );
        }
        for bad in ["", "   ", "llama3", "hy-mt1", "qwen3"] {
            assert!(bad.parse::<ChatTemplateFamily>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn hy_mt2_renders_single_turn_system_and_multi_turn_with_assistant_generation_prompt() {
        let single = render_chat_prompt(
            ChatTemplateFamily::HyMt2,
            &[msg(WireRole::User, "Hello")],
            RenderOptions::default(),
        )
        .unwrap();
        assert_eq!(single, format!("{HY_BOS}{HY_USER}Hello{HY_ASSISTANT}"));

        let with_system = render_chat_prompt(
            ChatTemplateFamily::HyMt2,
            &[
                msg(WireRole::System, "Translate into Japanese."),
                msg(WireRole::User, "Good morning"),
            ],
            RenderOptions::default(),
        )
        .unwrap();
        assert_eq!(
            with_system,
            format!(
                "{HY_BOS}Translate into Japanese.{HY_SYSTEM_END}{HY_USER}Good morning{HY_ASSISTANT}"
            )
        );

        let multi = render_chat_prompt(
            ChatTemplateFamily::HyMt2,
            &[
                msg(WireRole::User, "Hi"),
                msg(WireRole::Assistant, "Bonjour"),
                msg(WireRole::User, "Thanks"),
            ],
            RenderOptions::default(),
        )
        .unwrap();
        assert_eq!(
            multi,
            format!(
                "{HY_BOS}{HY_USER}Hi{HY_ASSISTANT}Bonjour{HY_ASSISTANT_END}{HY_USER}Thanks{HY_ASSISTANT}"
            )
        );
    }

    #[test]
    fn qwen35_renders_non_thinking_and_thinking_prompts_matching_built_in_template() {
        let disabled = render_chat_prompt(
            ChatTemplateFamily::Qwen35,
            &[
                msg(WireRole::System, " Fix typos. "),
                msg(WireRole::User, " teh cat "),
            ],
            RenderOptions {
                disable_thinking: true,
            },
        )
        .unwrap();
        assert_eq!(
            disabled,
            "<|im_start|>system\nFix typos.<|im_end|>\n<|im_start|>user\nteh cat<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n"
        );

        let enabled = render_chat_prompt(
            ChatTemplateFamily::Qwen35,
            &[msg(WireRole::User, "Hello")],
            RenderOptions {
                disable_thinking: false,
            },
        )
        .unwrap();
        assert_eq!(
            enabled,
            "<|im_start|>user\nHello<|im_end|>\n<|im_start|>assistant\n<think>\n"
        );
    }

    #[test]
    fn render_with_prefix_extracts_stable_system_prefix_and_omits_it_without_system_message() {
        for family in ChatTemplateFamily::ALL {
            let options = RenderOptions {
                disable_thinking: family.supports_thinking_toggle(),
            };
            let first = render_chat_prompt_with_prefix(
                family,
                &[
                    msg(WireRole::System, "Fix dictation mistakes."),
                    msg(WireRole::User, "First utterance."),
                ],
                options,
            )
            .unwrap();
            let second = render_chat_prompt_with_prefix(
                family,
                &[
                    msg(WireRole::System, "Fix dictation mistakes."),
                    msg(WireRole::User, "Second different utterance."),
                ],
                options,
            )
            .unwrap();
            let changed = render_chat_prompt_with_prefix(
                family,
                &[
                    msg(WireRole::System, "Translate into French."),
                    msg(WireRole::User, "First utterance."),
                ],
                options,
            )
            .unwrap();
            let no_system =
                render_chat_prompt_with_prefix(family, &[msg(WireRole::User, "Solo.")], options)
                    .unwrap();

            let prefix = first.system_prefix.as_deref().expect("system prefix");
            assert!(first.prompt.starts_with(prefix));
            assert!(prefix.len() < first.prompt.len());
            assert_eq!(second.system_prefix.as_deref(), Some(prefix));
            assert_ne!(changed.system_prefix.as_deref(), Some(prefix));
            assert_eq!(no_system.system_prefix, None);
        }
    }

    #[test]
    fn rejects_empty_non_user_tail_mid_system_and_nul_messages() {
        for family in ChatTemplateFamily::ALL {
            assert!(render_chat_prompt(family, &[], RenderOptions::default()).is_err());
            assert!(
                render_chat_prompt(
                    family,
                    &[msg(WireRole::System, "only system")],
                    RenderOptions::default(),
                )
                .is_err()
            );
            assert!(
                render_chat_prompt(
                    family,
                    &[msg(WireRole::User, "hi"), msg(WireRole::Assistant, "ok")],
                    RenderOptions::default(),
                )
                .is_err()
            );
            assert!(
                render_chat_prompt(
                    family,
                    &[
                        msg(WireRole::User, "first"),
                        msg(WireRole::System, "late system"),
                        msg(WireRole::User, "second"),
                    ],
                    RenderOptions::default(),
                )
                .is_err()
            );
            assert!(
                render_chat_prompt(
                    family,
                    &[msg(WireRole::User, "bad\0text")],
                    RenderOptions::default(),
                )
                .is_err()
            );
        }
    }
}
