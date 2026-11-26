/// Decodes raw token byte streams into valid UTF-8 deltas without breaking multi-byte
/// characters split across token boundaries.
#[derive(Default)]
pub(crate) struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        if bytes.is_empty() {
            return String::new();
        }
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        while !self.pending.is_empty() {
            match std::str::from_utf8(&self.pending) {
                Ok(valid) => {
                    out.push_str(valid);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        let valid = std::str::from_utf8(&self.pending[..valid_up_to])
                            .expect("prefix was validated as UTF-8");
                        out.push_str(valid);
                        self.pending.drain(..valid_up_to);
                    }
                    match err.error_len() {
                        Some(invalid_len) => {
                            out.push(char::REPLACEMENT_CHARACTER);
                            self.pending.drain(..invalid_len);
                        }
                        None => break,
                    }
                }
            }
        }
        out
    }

    /// Flushes any trailing incomplete sequence at end-of-stream as replacement character(s).
    pub(crate) fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let remainder = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        remainder
    }
}

#[cfg(test)]
mod tests {
    use super::Utf8StreamDecoder;

    #[test]
    fn reassembles_multibyte_utf8_split_byte_by_byte() {
        let sample = "Hello, world! \u{4F60}\u{597D}\u{1F680}";
        let mut decoder = Utf8StreamDecoder::default();
        let mut collected = String::new();
        for byte in sample.as_bytes() {
            collected.push_str(&decoder.push(&[*byte]));
        }
        collected.push_str(&decoder.finish());
        assert_eq!(collected, sample);
    }

    #[test]
    fn replaces_invalid_bytes_and_flushes_truncated_tail() {
        let mut decoder = Utf8StreamDecoder::default();
        let invalid = [u8::MAX, b'a'];
        assert_eq!(decoder.push(&invalid), "\u{FFFD}a");

        let truncated = &"\u{4F60}".as_bytes()[..1];
        assert!(decoder.push(truncated).is_empty());
        assert_eq!(decoder.finish(), "\u{FFFD}");
        assert!(decoder.finish().is_empty());
    }
}
