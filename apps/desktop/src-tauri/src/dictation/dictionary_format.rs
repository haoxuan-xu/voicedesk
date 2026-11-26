//! UTF-8 (with optional BOM) decoding plus TXT and RFC 4180 CSV codecs for the personal
//! dictionary.

use std::path::Path;

use dictation_types::{Language, Term, TermSource};
use serde::{Deserialize, Serialize};

use super::dictionary::clean_aliases;

/// Separator between multiple aliases inside a single CSV `aliases` cell.
pub(crate) const ALIAS_SEPARATOR: char = '|';
pub(crate) const CSV_HEADER: &str = "canonical,aliases,language,source";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DictionaryFileFormat {
    Txt,
    Csv,
}

impl DictionaryFileFormat {
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Csv => "csv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ImportFormatErrorReason {
    MalformedCsv,
    TooManyColumns,
    EmptyCanonical,
    InvalidLanguage,
    InvalidSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportFormatError {
    pub line: usize,
    pub reason: ImportFormatErrorReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ImportFileRejectReason {
    InvalidEncoding,
    FileTooLarge,
    UnsupportedFormat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedImportTerm {
    pub line: usize,
    pub canonical: String,
    pub aliases: Vec<String>,
    pub language: Option<Language>,
    pub source: TermSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedImportFile {
    pub total_rows: usize,
    pub terms: Vec<ParsedImportTerm>,
    pub errors: Vec<ImportFormatError>,
}

pub(crate) fn detect_format(path: &Path) -> Option<DictionaryFileFormat> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("txt") {
        Some(DictionaryFileFormat::Txt)
    } else if ext.eq_ignore_ascii_case("csv") {
        Some(DictionaryFileFormat::Csv)
    } else {
        None
    }
}

/// Decodes raw file bytes as UTF-8, stripping an optional UTF-8 BOM and rejecting NUL bytes
/// (such as BOM-less UTF-16 or binary payloads).
pub(crate) fn decode_utf8_text(bytes: &[u8]) -> Result<&str, ImportFileRejectReason> {
    let text = std::str::from_utf8(bytes).map_err(|_| ImportFileRejectReason::InvalidEncoding)?;
    if text.contains('\0') {
        return Err(ImportFileRejectReason::InvalidEncoding);
    }
    Ok(text.strip_prefix('\u{FEFF}').unwrap_or(text))
}

pub(crate) fn parse_txt(text: &str) -> ParsedImportFile {
    let mut total_rows = 0usize;
    let mut terms = Vec::new();
    for (index, raw_line) in text.lines().enumerate() {
        let canonical = raw_line.trim();
        if canonical.is_empty() {
            continue;
        }
        total_rows += 1;
        terms.push(ParsedImportTerm {
            line: index + 1,
            canonical: canonical.to_owned(),
            aliases: Vec::new(),
            language: None,
            source: TermSource::Manual,
        });
    }
    ParsedImportFile {
        total_rows,
        terms,
        errors: Vec::new(),
    }
}

fn parse_csv_line(line: &str) -> Result<Vec<String>, ImportFormatErrorReason> {
    let mut fields = Vec::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    loop {
        let field_start = i;
        while chars.get(i).is_some_and(|ch| *ch == ' ' || *ch == '\t') {
            i += 1;
        }
        if chars.get(i) == Some(&'"') {
            i += 1;
            let mut value = String::new();
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '"' {
                    if chars.get(i + 1) == Some(&'"') {
                        value.push('"');
                        i += 2;
                    } else {
                        i += 1;
                        closed = true;
                        break;
                    }
                } else {
                    value.push(chars[i]);
                    i += 1;
                }
            }
            if !closed {
                return Err(ImportFormatErrorReason::MalformedCsv);
            }
            while chars.get(i).is_some_and(|ch| *ch == ' ' || *ch == '\t') {
                i += 1;
            }
            fields.push(value);
            match chars.get(i) {
                Some(&',') => i += 1,
                None => break,
                Some(_) => return Err(ImportFormatErrorReason::MalformedCsv),
            }
        } else {
            i = field_start;
            let mut value = String::new();
            while i < chars.len() && chars[i] != ',' {
                if chars[i] == '"' {
                    return Err(ImportFormatErrorReason::MalformedCsv);
                }
                value.push(chars[i]);
                i += 1;
            }
            fields.push(value);
            if i < chars.len() && chars[i] == ',' {
                i += 1;
            } else {
                break;
            }
        }
    }
    Ok(fields)
}

/// Recognizes only the fixed export format header `canonical,aliases,language,source`; any other
/// first row is parsed as data without hardcoding language-specific header synonyms.
fn is_csv_header(fields: &[String]) -> bool {
    matches!(
        fields,
        [c, a, l, s]
            if c.trim().eq_ignore_ascii_case("canonical")
                && a.trim().eq_ignore_ascii_case("aliases")
                && l.trim().eq_ignore_ascii_case("language")
                && s.trim().eq_ignore_ascii_case("source")
    )
}

fn parse_csv_source(raw: &str) -> Result<TermSource, ImportFormatErrorReason> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(TermSource::Manual.as_str()) {
        Ok(TermSource::Manual)
    } else if trimmed.eq_ignore_ascii_case(TermSource::Learned.as_str()) {
        Ok(TermSource::Learned)
    } else {
        Err(ImportFormatErrorReason::InvalidSource)
    }
}

pub(crate) fn parse_csv(text: &str) -> ParsedImportFile {
    let mut total_rows = 0usize;
    let mut terms = Vec::new();
    let mut errors = Vec::new();
    let mut checked_header = false;

    for (index, raw_line) in text.lines().enumerate() {
        let line = index + 1;
        if raw_line.trim().is_empty() {
            continue;
        }
        let fields = match parse_csv_line(raw_line) {
            Ok(fields) => fields,
            Err(reason) => {
                checked_header = true;
                total_rows += 1;
                errors.push(ImportFormatError { line, reason });
                continue;
            }
        };
        if !checked_header {
            checked_header = true;
            if is_csv_header(&fields) {
                continue;
            }
        }
        total_rows += 1;
        let (raw_canonical, raw_aliases, raw_language, raw_source) = match fields.as_slice() {
            [] => continue,
            [c] => (c.as_str(), "", "", ""),
            [c, a] => (c.as_str(), a.as_str(), "", ""),
            [c, a, l] => (c.as_str(), a.as_str(), l.as_str(), ""),
            [c, a, l, s] => (c.as_str(), a.as_str(), l.as_str(), s.as_str()),
            _ => {
                errors.push(ImportFormatError {
                    line,
                    reason: ImportFormatErrorReason::TooManyColumns,
                });
                continue;
            }
        };
        let canonical = raw_canonical.trim();
        if canonical.is_empty() {
            errors.push(ImportFormatError {
                line,
                reason: ImportFormatErrorReason::EmptyCanonical,
            });
            continue;
        }
        let language = {
            let trimmed = raw_language.trim();
            if trimmed.is_empty() {
                None
            } else {
                match Language::parse(trimmed) {
                    Ok(lang) => Some(lang),
                    Err(_) => {
                        errors.push(ImportFormatError {
                            line,
                            reason: ImportFormatErrorReason::InvalidLanguage,
                        });
                        continue;
                    }
                }
            }
        };
        let source = match parse_csv_source(raw_source) {
            Ok(source) => source,
            Err(reason) => {
                errors.push(ImportFormatError { line, reason });
                continue;
            }
        };
        let raw_alias_list: Vec<String> = raw_aliases
            .split(ALIAS_SEPARATOR)
            .map(str::to_owned)
            .collect();
        let aliases = clean_aliases(canonical, &raw_alias_list);
        terms.push(ParsedImportTerm {
            line,
            canonical: canonical.to_owned(),
            aliases,
            language,
            source,
        });
    }

    ParsedImportFile {
        total_rows,
        terms,
        errors,
    }
}

pub(crate) fn parse_import_text(format: DictionaryFileFormat, text: &str) -> ParsedImportFile {
    match format {
        DictionaryFileFormat::Txt => parse_txt(text),
        DictionaryFileFormat::Csv => parse_csv(text),
    }
}

pub(crate) fn format_txt_export(terms: &[Term]) -> String {
    let mut out = String::new();
    for term in terms {
        out.push_str(&term.canonical);
        out.push('\n');
    }
    out
}

fn csv_escape(field: &str) -> String {
    let needs_quotes = field.contains([',', '"', '\n', '\r'])
        || field.starts_with([' ', '\t'])
        || field.ends_with([' ', '\t']);
    if !needs_quotes {
        return field.to_owned();
    }
    let mut out = String::with_capacity(field.len() + 2);
    out.push('"');
    for ch in field.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

pub(crate) fn format_csv_export(terms: &[Term]) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    let separator = ALIAS_SEPARATOR.to_string();
    for term in terms {
        let aliases = term.aliases.join(&separator);
        let language = term
            .language
            .as_ref()
            .map(Language::code)
            .unwrap_or_default();
        out.push_str(&csv_escape(&term.canonical));
        out.push(',');
        out.push_str(&csv_escape(&aliases));
        out.push(',');
        out.push_str(&csv_escape(&language));
        out.push(',');
        out.push_str(term.source.as_str());
        out.push('\n');
    }
    out
}

pub(crate) fn format_export(format: DictionaryFileFormat, terms: &[Term]) -> String {
    match format {
        DictionaryFileFormat::Txt => format_txt_export(terms),
        DictionaryFileFormat::Csv => format_csv_export(terms),
    }
}

#[cfg(test)]
#[path = "dictionary_format_tests.rs"]
mod tests;
