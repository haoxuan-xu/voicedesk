use platform_linux::{
    ClipboardContents, ClipboardEntry, ClipboardSnapshot, FORMAT_BYTES, FORMAT_U16, FORMAT_U32,
    TargetKind, classify_target, encode_latin1, is_offered_text_target,
};

#[test]
fn icccm_control_and_metadata_targets_are_classified_as_metadata() {
    for name in [
        "TARGETS",
        "TIMESTAMP",
        "MULTIPLE",
        "ATOM_PAIR",
        "DELETE",
        "INSERT_SELECTION",
        "INSERT_PROPERTY",
        "SAVE_TARGETS",
        "x-kde-passwordManagerHint",
    ] {
        assert_eq!(classify_target(name), TargetKind::Metadata, "{name}");
    }
}

#[test]
fn safe_text_rich_text_file_and_image_targets_are_classified_as_safe_data() {
    for name in [
        "UTF8_STRING",
        "STRING",
        "COMPOUND_TEXT",
        "TEXT",
        "text/plain",
        "text/plain;charset=utf-8",
        "text/plain; charset=UTF-8",
        "text/html",
        "text/rtf",
        "application/rtf",
        "text/csv",
        "text/markdown",
        "text/uri-list",
        "x-special/gnome-copied-files",
        "application/x-kde-cutselection",
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/bmp",
        "image/webp",
        "image/tiff",
        "image/svg+xml",
    ] {
        assert_eq!(classify_target(name), TargetKind::SafeData, "{name}");
    }
}

#[test]
fn private_and_unknown_targets_are_classified_as_unsupported() {
    for name in [
        "application/x-proprietary-object",
        "application/x-custom-web-data",
        "CUSTOM_BUFFER_CONTENTS",
    ] {
        assert_eq!(classify_target(name), TargetKind::Unsupported, "{name}");
    }
}

#[test]
fn snapshot_distinguishes_empty_full_partial_and_unreadable_clipboards() {
    assert_eq!(
        ClipboardSnapshot::from_captured(false, Vec::new(), false),
        ClipboardSnapshot::Contents(ClipboardContents::empty())
    );

    let entries = vec![ClipboardEntry::utf8("UTF8_STRING", "hello")];
    let full = ClipboardSnapshot::from_captured(true, entries.clone(), false);
    assert_eq!(
        full,
        ClipboardSnapshot::Contents(ClipboardContents {
            entries: entries.clone()
        })
    );
    assert!(full.readable().is_some());

    let partial = ClipboardSnapshot::from_captured(true, entries.clone(), true);
    assert_eq!(
        partial,
        ClipboardSnapshot::Partial(ClipboardContents { entries })
    );
    assert!(partial.readable().is_some());

    let unreadable = ClipboardSnapshot::from_captured(true, Vec::new(), true);
    assert_eq!(unreadable, ClipboardSnapshot::Unreadable);
    assert_eq!(unreadable.readable(), None);
    assert_eq!(
        ClipboardSnapshot::from_captured(true, Vec::new(), false),
        ClipboardSnapshot::Unreadable
    );
}

#[test]
fn offered_text_targets_exclude_metadata_and_latin1_replaces_non_latin1() {
    for target in [
        "UTF8_STRING",
        "STRING",
        "TEXT",
        "text/plain",
        "text/plain;charset=utf-8",
        "text/plain; charset=UTF-8",
    ] {
        assert!(is_offered_text_target(target), "{target}");
    }
    for non_content in [
        "TARGETS",
        "TIMESTAMP",
        "SAVE_TARGETS",
        "x-kde-passwordManagerHint",
        "image/png",
    ] {
        assert!(!is_offered_text_target(non_content), "{non_content}");
    }

    assert_eq!(encode_latin1("café 你好"), b"caf\xe9 ??");
    assert_eq!((FORMAT_BYTES, FORMAT_U16, FORMAT_U32), (8, 16, 32));
}
