//! Rules applied to recognised text: joining segments, finding the language most of it is in,
//! comparing spellings, taking out fillers, fitting punctuation to the script it is written in,
//! stripping stray horizontal space before full-width and ideographic punctuation, and writing
//! Chinese in simplified or traditional characters. Every rule works the same for every language;
//! what differs between languages is data, in the package's configuration or the tables here.
//! Nothing here records, recognises, stores or inserts text.

mod case;
mod chinese_script;
mod config;
mod continuation_spacing;
mod diff;
mod filler;
mod language_share;
mod mark_data;
mod pause_data;
mod punctuation_data;
mod punctuation_spacing;
mod punctuation_width;
mod script_data;
mod segment_joining;
mod terms;

pub use case::{fold_case, restore_spelling};
pub use chinese_script::write_chinese;
pub use config::{BUNDLED_CONFIG, TextConfig};
pub use continuation_spacing::{last_insertion_char, needs_leading_space};
pub use diff::{LearningDiffConfig, LearningPair, extract_learning_pairs, grapheme_similarity};
pub use filler::remove_fillers;
pub use language_share::{dominant_language, is_code_mixed};
pub use punctuation_spacing::tighten_punctuation;
pub use punctuation_width::fit_punctuation;
pub use segment_joining::{join_segment_texts, transcript_from_segments};
pub use terms::restore_terms;
