use dictation_types::{AppError, AppResult, PromptVariable, Term};

/// Formats enabled personal dictionary terms for language-model prompts.
///
/// Deduplicates by canonical spelling and appends distinct non-blank aliases in parentheses when
/// present so correction and mode prompts can recognise misheard forms without hardcoding any
/// language.
pub(crate) fn format_terms(terms: &[Term]) -> Option<String> {
    let mut entries: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for term in terms.iter().filter(|term| term.enabled) {
        let word = term.canonical.trim();
        if word.is_empty() || seen.contains(&word) {
            continue;
        }
        seen.push(word);
        let mut aliases: Vec<&str> = Vec::new();
        for alias in &term.aliases {
            let trimmed = alias.trim();
            if !trimmed.is_empty() && trimmed != word && !aliases.contains(&trimmed) {
                aliases.push(trimmed);
            }
        }
        if aliases.is_empty() {
            entries.push(word.to_owned());
        } else {
            entries.push(format!("{word} ({})", aliases.join(", ")));
        }
    }
    (!entries.is_empty()).then(|| entries.join(", "))
}

/// Rejects a non-blank dictionary append template that omits the `{terms}` placeholder.
pub(crate) fn validate_dictionary_template(
    dictionary_template: Option<&str>,
    label: &str,
) -> AppResult<()> {
    if let Some(template) = dictionary_template {
        let placeholder = PromptVariable::DictionaryTerms.placeholder();
        if !template.trim().is_empty() && !template.contains(&placeholder) {
            return Err(AppError::validation(format!(
                "{label} dictionary template must contain {placeholder}"
            )));
        }
    }
    Ok(())
}

/// Appends `dictionary_template` with `{terms}` substituted to `prompt` when enabled dictionary
/// terms exist and `dictionary_template` is non-blank. Invents no prompt wording.
pub(crate) fn append_dictionary_template(
    prompt: String,
    dictionary_template: Option<&str>,
    terms: &[Term],
) -> String {
    let Some(list) = format_terms(terms) else {
        return prompt;
    };
    let Some(template) = dictionary_template
        .map(str::trim)
        .filter(|template| !template.is_empty())
    else {
        return prompt;
    };
    let placeholder = PromptVariable::DictionaryTerms.placeholder();
    let section = template.replace(&placeholder, &list);
    format!("{prompt}\n\n{section}")
}
