use dictation_types::{Language, Languages};

/// The languages to pass to filler removal: the single language reported by the recogniser when
/// available, or otherwise the full configured language list so `ordinary_in` guards protect
/// fillers that are ordinary words in another configured language.
pub(crate) fn filler_languages(found: Option<&Language>, requested: &Languages) -> Vec<Language> {
    match found {
        Some(language) => vec![language.clone()],
        None => requested.as_slice().to_vec(),
    }
}
