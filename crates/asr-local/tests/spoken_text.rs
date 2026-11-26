use asr_local::spoken_text;

#[test]
fn a_tag_left_without_its_language_is_taken_off() {
    assert_eq!(
        spoken_text("<asr_text>行，我觉得可以。"),
        "行，我觉得可以。"
    );
}

#[test]
fn the_notes_before_the_tag_are_taken_off() {
    assert_eq!(spoken_text("language Chinese<asr_text>你好。"), "你好。");
}

#[test]
fn output_without_a_tag_is_all_text() {
    assert_eq!(spoken_text(" Hello there. "), "Hello there.");
}

#[test]
fn no_language_with_nothing_after_it_is_silence() {
    assert_eq!(spoken_text("language None<asr_text>"), "");
}
