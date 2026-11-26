#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationState {
    Idle,
    Recording,
    /// Recognising, cleaning up and inserting what was recorded.
    Processing,
}
