use super::*;

#[test]
fn notification_message_normalization_drops_blank_and_defaults_empty_title() {
    assert_eq!(NotificationMessage::new("", "").normalized(), None);
    assert_eq!(NotificationMessage::new("   ", " \n ").normalized(), None);
    assert_eq!(
        NotificationMessage::new("  ", "  Microphone unavailable  ").normalized(),
        Some(NotificationMessage::new(APP_NAME, "Microphone unavailable"))
    );
    assert_eq!(
        NotificationMessage::new(" Dictation failed ", " Check settings ").normalized(),
        Some(NotificationMessage::new(
            "Dictation failed",
            "Check settings"
        ))
    );
}
