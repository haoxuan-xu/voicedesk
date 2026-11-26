use std::borrow::Cow;

use crate::{AppError, AppResult, InsertMethod, Language, ModeId};

/// Written `{name}` in a template; only these are supplied by the flow, see
/// [`Mode::placeholders`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PromptVariable {
    /// The recognised speech.
    Text,
    SelectedText,
    ClipboardText,
    AppScene,
    Languages,
    TargetLanguage,
    DictionaryTerms,
}

impl PromptVariable {
    pub const ALL: [Self; 7] = [
        Self::Text,
        Self::SelectedText,
        Self::ClipboardText,
        Self::AppScene,
        Self::Languages,
        Self::TargetLanguage,
        Self::DictionaryTerms,
    ];

    /// The name used between braces in a template.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::SelectedText => "selected",
            Self::ClipboardText => "clipboard",
            Self::AppScene => "scene",
            Self::Languages => "languages",
            Self::TargetLanguage => "target_language",
            Self::DictionaryTerms => "terms",
        }
    }

    /// Looks up a flow variable by its placeholder name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|var| var.name() == name)
    }

    /// For example `{text}`.
    pub fn placeholder(&self) -> String {
        format!("{{{}}}", self.name())
    }
}

fn is_placeholder_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmStep {
    pub prompt_template: String,
    /// Input shorter than this many characters skips the language model.
    pub skip_under_chars: Option<usize>,
}

impl LlmStep {
    /// Substitutes known [`PromptVariable`] placeholders in one pass so substituted values
    /// (such as spoken `{text}`) are never expanded again. Missing flow variables become empty;
    /// unknown `{name}` placeholders and non-placeholder braces stay verbatim.
    pub fn render<'a>(
        &self,
        mut resolve: impl FnMut(PromptVariable) -> Option<Cow<'a, str>>,
    ) -> String {
        let mut out = String::with_capacity(self.prompt_template.len());
        let mut rest = self.prompt_template.as_str();
        while let Some(open) = rest.find('{') {
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('}') else {
                break;
            };
            let name = &after_open[..close];
            if is_placeholder_name(name) {
                out.push_str(&rest[..open]);
                if let Some(variable) = PromptVariable::from_name(name) {
                    if let Some(value) = resolve(variable) {
                        out.push_str(&value);
                    }
                } else {
                    out.push_str(&rest[open..open + 1 + close + 1]);
                }
                rest = &after_open[close + 1..];
            } else {
                out.push_str(&rest[..open + 1]);
                rest = after_open;
            }
        }
        out.push_str(rest);
        out
    }
}

/// Where a mode's final output goes once processing finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModeOutput {
    /// Insert the resulting text into the active application.
    Insert,
    /// Deliver the result through events for UI display without touching the active application
    /// or clipboard.
    DisplayOnly,
}

/// What happens to recognised speech before it is inserted or displayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mode {
    pub id: ModeId,
    pub name: String,
    /// `None` applies text rules only.
    pub llm: Option<LlmStep>,
    /// `None` uses the user's setting when `output` is [`ModeOutput::Insert`].
    pub insert_method: Option<InsertMethod>,
    pub target_language: Option<Language>,
    pub output: ModeOutput,
}

impl Mode {
    pub fn without_llm(id: ModeId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            llm: None,
            insert_method: None,
            target_language: None,
            output: ModeOutput::Insert,
        }
    }

    pub fn with_llm(
        id: ModeId,
        name: impl Into<String>,
        prompt_template: impl Into<String>,
    ) -> Self {
        Self {
            llm: Some(LlmStep {
                prompt_template: prompt_template.into(),
                skip_under_chars: None,
            }),
            ..Self::without_llm(id, name)
        }
    }

    pub fn with_output(mut self, output: ModeOutput) -> Self {
        self.output = output;
        self
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.id.is_empty() {
            return Err(AppError::validation("mode ID must not be empty"));
        }
        if self.name.trim().is_empty() {
            return Err(AppError::validation("mode name must not be empty"));
        }
        if let Some(step) = &self.llm
            && step.prompt_template.trim().is_empty()
        {
            return Err(AppError::validation(format!(
                "mode '{}' uses a language model but has no prompt",
                self.id
            )));
        }
        Ok(())
    }

    /// In order of first appearance; names are letters, digits and underscores in braces.
    pub fn placeholders(&self) -> Vec<&str> {
        let Some(step) = &self.llm else {
            return Vec::new();
        };
        let mut names: Vec<&str> = Vec::new();
        let mut rest = step.prompt_template.as_str();
        while let Some(open) = rest.find('{') {
            rest = &rest[open + 1..];
            let Some(close) = rest.find('}') else { break };
            let name = &rest[..close];
            if is_placeholder_name(name) {
                if !names.contains(&name) {
                    names.push(name);
                }
                rest = &rest[close + 1..];
            }
        }
        names
    }

    pub fn uses(&self, variable: PromptVariable) -> bool {
        self.placeholders().contains(&variable.name())
    }

    /// Renders the mode's prompt template using `resolve`, or returns `None` when the mode has
    /// no language-model step.
    pub fn render_prompt<'a>(
        &self,
        resolve: impl FnMut(PromptVariable) -> Option<Cow<'a, str>>,
    ) -> Option<String> {
        self.llm.as_ref().map(|step| step.render(resolve))
    }

    pub fn should_run_llm(&self, char_count: usize) -> bool {
        self.llm
            .as_ref()
            .is_some_and(|step| step.skip_under_chars.is_none_or(|min| char_count >= min))
    }
}
