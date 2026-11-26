use crate::{AppError, AppResult, Language, RuleId, TermId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TermKind {
    #[default]
    Word,
    /// Spelling and casing must be kept exactly.
    ExactSpelling,
    ProperNoun,
}

named_values!(TermKind, "term kind", {
    Word => "word",
    ExactSpelling => "exact-spelling",
    ProperNoun => "proper-noun",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TermSource {
    #[default]
    Manual,
    Learned,
}

named_values!(TermSource, "term source", {
    Manual => "manual",
    Learned => "learned",
});

/// Aliases are written back as the canonical spelling.
#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    pub id: TermId,
    pub canonical: String,
    pub aliases: Vec<String>,
    pub phonemes: Option<String>,
    pub kind: TermKind,
    pub source: TermSource,
    /// `None` applies across every language.
    pub language: Option<Language>,
    /// `None` leaves it to configuration.
    pub weight: Option<f32>,
    pub enabled: bool,
}

impl Term {
    /// Creates an enabled manual term. Fails when `canonical` is blank.
    pub fn new(
        id: TermId,
        canonical: impl Into<String>,
        kind: TermKind,
        language: impl Into<Option<Language>>,
    ) -> AppResult<Self> {
        let canonical = canonical.into();
        if canonical.trim().is_empty() {
            return Err(AppError::validation("term text must not be empty"));
        }
        Ok(Self {
            id,
            canonical,
            aliases: Vec::new(),
            phonemes: None,
            kind,
            source: TermSource::Manual,
            language: language.into(),
            weight: None,
            enabled: true,
        })
    }

    pub fn with_source(mut self, source: TermSource) -> Self {
        self.source = source;
        self
    }

    pub fn with_aliases<I, S>(mut self, aliases: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.aliases = aliases
            .into_iter()
            .map(Into::into)
            .filter(|alias: &String| !alias.trim().is_empty())
            .collect();
        self
    }

    pub fn with_phonemes(mut self, phonemes: impl Into<String>) -> Self {
        self.phonemes = Some(phonemes.into());
        self
    }

    /// Sets the weight; negative values become zero and a value that is not a number clears it.
    pub fn with_weight(mut self, weight: f32) -> Self {
        self.weight = (!weight.is_nan()).then(|| weight.max(0.0));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReplacementKind {
    #[default]
    Exact,
    CaseInsensitive,
    Regex,
}

named_values!(ReplacementKind, "replacement kind", {
    Exact => "exact",
    CaseInsensitive => "case-insensitive",
    Regex => "regex",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacementRule {
    pub id: RuleId,
    pub pattern: String,
    pub replacement: String,
    pub kind: ReplacementKind,
    pub enabled: bool,
}

impl ReplacementRule {
    /// Creates an enabled rule. Fails when `pattern` is empty.
    pub fn new(
        id: RuleId,
        pattern: impl Into<String>,
        replacement: impl Into<String>,
        kind: ReplacementKind,
    ) -> AppResult<Self> {
        let pattern = pattern.into();
        if pattern.is_empty() {
            return Err(AppError::validation(
                "replacement rule pattern must not be empty",
            ));
        }
        Ok(Self {
            id,
            pattern,
            replacement: replacement.into(),
            kind,
            enabled: true,
        })
    }
}

/// Each (word, language) pair is its own entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FillerWord {
    pub word: String,
    pub language: Language,
    /// Languages in which the same spelling is an ordinary word.
    pub ordinary_in: Vec<Language>,
    pub is_builtin: bool,
}

impl FillerWord {
    pub fn new(word: impl Into<String>, language: Language, is_builtin: bool) -> Self {
        Self {
            word: word.into(),
            language,
            ordinary_in: Vec::new(),
            is_builtin,
        }
    }

    pub fn with_ordinary_in(mut self, languages: impl IntoIterator<Item = Language>) -> Self {
        self.ordinary_in = languages.into_iter().collect();
        self
    }
}
