//! What is kept on this machine between runs: dictation history, the personal dictionary, and
//! local vocabulary learning observations, each in its own database file.

mod dictionary;
mod history;
mod learning;
mod schema;

pub use dictionary::DictionaryFile;
pub use history::HistoryFile;
pub use learning::LearningFile;
