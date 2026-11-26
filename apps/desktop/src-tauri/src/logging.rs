//! Desktop logging configuration, privacy sanitization, and log plugin setup.

#[cfg(test)]
use std::path::PathBuf;

use serde::Deserialize;
use tauri::Runtime;
use tauri::plugin::TauriPlugin;
use tauri_plugin_log::{Builder, RotationStrategy, Target, TargetKind, TimezoneStrategy};

/// Stem of the log file inside the OS standard log directory (`voicedeck.log`).
pub(crate) const LOG_FILE_NAME: &str = "voicedeck";

/// Third-party targets kept at `Warn` to avoid verbose HTTP/window noise and header traces.
const QUIET_TARGETS: &[&str] = &[
    "hyper",
    "hyper_util",
    "reqwest",
    "rustls",
    "tao",
    "tokio_tungstenite",
    "tungstenite",
    "wry",
    "zbus",
];

const URL_SCHEMES: &[&str] = &["https://", "http://", "wss://", "ws://"];
const AUTH_SCHEMES: &[&str] = &["bearer ", "token ", "basic "];
const SECRET_KEYS: &[&str] = &[
    "api_key",
    "apikey",
    "api-key",
    "access_token",
    "authorization",
    "x-api-key",
    "secret_key",
    "secret",
    "token",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoggingConfig {
    pub(crate) max_file_size_bytes: u64,
    pub(crate) max_files: usize,
}

impl LoggingConfig {
    pub(crate) fn validate(&self) {
        assert!(
            self.max_file_size_bytes > 0,
            "product.conf.json app.logging.maxFileSizeBytes must be greater than zero"
        );
        assert!(
            self.max_files > 0,
            "product.conf.json app.logging.maxFiles must be greater than zero"
        );
    }

    /// Maps total file retention count (`max_files`, active file plus archives) to the
    /// log plugin's archive-only `KeepSome` count while preventing `KeepSome(0)` underflow.
    pub(crate) fn rotation_strategy(&self) -> RotationStrategy {
        self.validate();
        if self.max_files <= 1 {
            RotationStrategy::KeepOne
        } else {
            RotationStrategy::KeepSome(self.max_files - 1)
        }
    }
}

pub(crate) fn build_plugin<R: Runtime>(config: &LoggingConfig) -> TauriPlugin<R> {
    let builder = configure_builder(
        config,
        Target::new(TargetKind::LogDir {
            file_name: Some(LOG_FILE_NAME.to_owned()),
        }),
    );
    let builder = if cfg!(debug_assertions) {
        builder.target(Target::new(TargetKind::Stderr))
    } else {
        builder
    };
    builder.build()
}

#[cfg(test)]
pub(crate) fn build_builder_for_folder(config: &LoggingConfig, path: PathBuf) -> Builder {
    configure_builder(
        config,
        Target::new(TargetKind::Folder {
            path,
            file_name: Some(LOG_FILE_NAME.to_owned()),
        }),
    )
}

fn configure_builder(config: &LoggingConfig, file_target: Target) -> Builder {
    config.validate();
    let timezone = TimezoneStrategy::UseLocal;
    let mut builder = Builder::new()
        .clear_targets()
        .target(file_target)
        .max_file_size(u128::from(config.max_file_size_bytes))
        .rotation_strategy(config.rotation_strategy())
        .timezone_strategy(timezone.clone())
        .format(move |out, message, record| {
            let timestamp = format_timestamp(&timezone);
            let sanitized = sanitize_log_message(&message.to_string());
            out.finish(format_args!(
                "[{timestamp}][{}][{}] {sanitized}",
                record.level(),
                record.target()
            ));
        })
        .level(log::LevelFilter::Info);
    for target in QUIET_TARGETS {
        builder = builder.level_for(*target, log::LevelFilter::Warn);
    }
    builder
}

fn format_timestamp(timezone: &TimezoneStrategy) -> String {
    let now = timezone.get_now();
    let (off_h, off_m, _) = now.offset().as_hms();
    let month: u8 = now.month().into();
    let base = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}",
        now.year(),
        month,
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond(),
    );
    if off_h == 0 && off_m == 0 {
        format!("{base}Z")
    } else {
        let sign = if off_h < 0 || off_m < 0 { '-' } else { '+' };
        format!("{base}{sign}{:02}:{:02}", off_h.abs(), off_m.abs())
    }
}

/// Sanitizes every log line before writing to disk: flattens control breaks, strips credentials
/// and query/fragment portions of URLs (such as pre-signed download URLs or query hotwords), and
/// redacts common bearer/API key patterns.
pub(crate) fn sanitize_log_message(input: &str) -> String {
    let single_line = flatten_line_breaks(input);
    let urls_redacted = redact_urls(&single_line);
    redact_secrets(&urls_redacted)
}

fn flatten_line_breaks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch == '\r' || ch == '\n' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_url_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | ',')
}

fn redact_urls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while cursor < input.len() {
        let rest = &input[cursor..];
        let matched = URL_SCHEMES.iter().find(|scheme| {
            rest.len() >= scheme.len()
                && rest.is_char_boundary(scheme.len())
                && rest[..scheme.len()].eq_ignore_ascii_case(scheme)
        });
        if let Some(scheme) = matched {
            let end = rest
                .find(is_url_delimiter)
                .map_or(input.len(), |offset| cursor + offset);
            let raw_url = &input[cursor..end];
            out.push_str(&sanitize_single_url(raw_url, scheme.len()));
            cursor = end;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn sanitize_single_url(raw: &str, scheme_len: usize) -> String {
    let (before_query, had_query) = match raw.find(['?', '#']) {
        Some(pos) => (&raw[..pos], true),
        None => (raw, false),
    };
    let authority_and_path = &before_query[scheme_len..];
    let path_start = authority_and_path
        .find('/')
        .unwrap_or(authority_and_path.len());
    let authority = &authority_and_path[..path_start];
    let clean_authority = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    let mut out = String::with_capacity(before_query.len());
    out.push_str(&before_query[..scheme_len]);
    out.push_str(clean_authority);
    out.push_str(&authority_and_path[path_start..]);
    if had_query {
        out.push_str("?[REDACTED]");
    }
    out
}

fn is_secret_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '+' | '/' | '=')
}

fn redact_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    let bytes = input.as_bytes();
    while cursor < input.len() {
        let rest = &input[cursor..];
        let at_boundary =
            cursor == 0 || !bytes[cursor - 1].is_ascii_alphanumeric() && bytes[cursor - 1] != b'_';

        if at_boundary
            && let Some(prefix) = AUTH_SCHEMES.iter().find(|prefix| {
                rest.len() > prefix.len()
                    && rest.is_char_boundary(prefix.len())
                    && rest[..prefix.len()].eq_ignore_ascii_case(prefix)
            })
        {
            let value_start = cursor + prefix.len();
            let value_rest = &input[value_start..];
            let token_len = value_rest
                .find(|ch: char| !is_secret_token_char(ch))
                .unwrap_or(value_rest.len());
            if token_len > 0 {
                out.push_str(&input[cursor..value_start]);
                out.push_str("[REDACTED]");
                cursor = value_start + token_len;
                continue;
            }
        }

        if at_boundary && let Some(sep_end) = match_secret_key_assignment(rest) {
            let value_start = cursor + sep_end;
            let value_rest = &input[value_start..];
            let scheme_offset = AUTH_SCHEMES
                .iter()
                .find(|prefix| {
                    value_rest.len() > prefix.len()
                        && value_rest.is_char_boundary(prefix.len())
                        && value_rest[..prefix.len()].eq_ignore_ascii_case(prefix)
                })
                .map_or(0, |prefix| prefix.len());
            let secret_slice = &value_rest[scheme_offset..];
            let token_len = secret_slice
                .find(|ch: char| !is_secret_token_char(ch))
                .unwrap_or(secret_slice.len());
            if token_len > 0 {
                out.push_str(&input[cursor..value_start + scheme_offset]);
                out.push_str("[REDACTED]");
                cursor = value_start + scheme_offset + token_len;
                continue;
            }
        }

        if at_boundary && rest.starts_with("sk-") {
            let tail = &rest["sk-".len()..];
            let token_len = tail
                .find(|ch: char| !is_secret_token_char(ch))
                .unwrap_or(tail.len());
            if token_len > 0 {
                out.push_str("[REDACTED]");
                cursor += "sk-".len() + token_len;
                continue;
            }
        }

        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn match_secret_key_assignment(rest: &str) -> Option<usize> {
    let quote = rest
        .as_bytes()
        .first()
        .copied()
        .filter(|byte| matches!(byte, b'"' | b'\''));
    let key_start = usize::from(quote.is_some());
    let after_open = &rest[key_start..];
    for key in SECRET_KEYS {
        if after_open.len() <= key.len()
            || !after_open.is_char_boundary(key.len())
            || !after_open[..key.len()].eq_ignore_ascii_case(key)
        {
            continue;
        }
        let mut offset = key_start + key.len();
        if let Some(expected_quote) = quote {
            if rest.as_bytes().get(offset).copied() != Some(expected_quote) {
                continue;
            }
            offset += 1;
        }
        while rest[offset..].starts_with(' ') {
            offset += 1;
        }
        match rest[offset..].chars().next() {
            Some('=') => offset += 1,
            Some(':') => {
                offset += 1;
                while rest[offset..].starts_with(' ') {
                    offset += 1;
                }
            }
            _ => continue,
        }
        if rest[offset..].starts_with(['"', '\'']) {
            offset += 1;
        }
        return Some(offset);
    }
    None
}

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
