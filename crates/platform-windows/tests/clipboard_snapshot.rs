use platform_windows::clipboard_contents::{
    FORMAT_CAN_INCLUDE_HISTORY, FORMAT_CAN_UPLOAD_CLOUD, FORMAT_EXCLUDE_MONITOR,
};
use platform_windows::{
    ClipboardContents, ClipboardEntry, ClipboardFormat, ClipboardSnapshot, FormatDisposition,
    ObservedFormat, cf, classify_format, encode_utf16_nul, is_registered_format_id,
    should_read_format,
};

fn std_ok(id: u32, data: &[u8]) -> ObservedFormat {
    ObservedFormat {
        format: ClipboardFormat::Standard(id),
        data: Some(data.to_vec()),
    }
}

fn std_missing(id: u32) -> ObservedFormat {
    ObservedFormat {
        format: ClipboardFormat::Standard(id),
        data: None,
    }
}

fn reg_ok(name: &str, data: &[u8]) -> ObservedFormat {
    ObservedFormat {
        format: ClipboardFormat::Registered(name.to_owned()),
        data: Some(data.to_vec()),
    }
}

fn reg_missing(name: &str) -> ObservedFormat {
    ObservedFormat {
        format: ClipboardFormat::Registered(name.to_owned()),
        data: None,
    }
}

#[test]
fn empty_clipboard_is_read_as_empty_contents() {
    assert_eq!(
        ClipboardSnapshot::from_read(Vec::new()),
        ClipboardSnapshot::Contents(ClipboardContents::default())
    );
}

#[test]
fn unicode_text_with_synthesized_ansi_and_ole_metadata_is_complete() {
    let text = encode_utf16_nul("你好, world!");
    let snapshot = ClipboardSnapshot::from_read([
        reg_missing("DataObject"),
        std_ok(cf::UNICODETEXT, &text),
        std_ok(cf::LOCALE, &[0x09, 0x04, 0x00, 0x00]),
        std_missing(cf::TEXT),
        std_missing(cf::OEMTEXT),
        reg_missing("Ole Private Data"),
        reg_missing(FORMAT_CAN_INCLUDE_HISTORY),
        reg_missing(FORMAT_CAN_UPLOAD_CLOUD),
        reg_missing(FORMAT_EXCLUDE_MONITOR),
    ]);
    let expected = ClipboardContents {
        entries: vec![
            ClipboardEntry {
                format: ClipboardFormat::Standard(cf::UNICODETEXT),
                data: text,
            },
            ClipboardEntry {
                format: ClipboardFormat::Standard(cf::LOCALE),
                data: vec![0x09, 0x04, 0x00, 0x00],
            },
        ],
    };
    assert_eq!(snapshot, ClipboardSnapshot::Contents(expected.clone()));
    assert_eq!(snapshot.readable(), Some(&expected));
}

#[test]
fn screenshot_with_png_dib_and_synthesized_bitmap_is_complete() {
    let snapshot = ClipboardSnapshot::from_read([
        reg_ok("PNG", b"png-bytes"),
        std_ok(cf::DIBV5, b"dibv5-bytes"),
        std_ok(cf::DIB, b"dib-bytes"),
        std_missing(cf::BITMAP),
    ]);
    let ClipboardSnapshot::Contents(contents) = snapshot else {
        panic!("expected complete snapshot, got {snapshot:?}");
    };
    assert_eq!(contents.entries.len(), 3);
    assert_eq!(
        contents.entries[0].format,
        ClipboardFormat::Registered("PNG".to_owned())
    );
    assert_eq!(
        contents.entries[1].format,
        ClipboardFormat::Standard(cf::DIBV5)
    );
    assert_eq!(
        contents.entries[2].format,
        ClipboardFormat::Standard(cf::DIB)
    );
}

#[test]
fn ansi_text_is_kept_when_unicode_text_is_absent_or_unreadable() {
    let snapshot = ClipboardSnapshot::from_read([std_ok(cf::TEXT, b"plain\0")]);
    assert_eq!(
        snapshot,
        ClipboardSnapshot::Contents(ClipboardContents {
            entries: vec![ClipboardEntry {
                format: ClipboardFormat::Standard(cf::TEXT),
                data: b"plain\0".to_vec(),
            }],
        })
    );

    let partial = ClipboardSnapshot::from_read([
        std_missing(cf::UNICODETEXT),
        std_ok(cf::TEXT, b"fallback\0"),
    ]);
    assert!(matches!(partial, ClipboardSnapshot::Partial(_)));
    assert_eq!(partial.readable().unwrap().entries.len(), 1);
}

#[test]
fn files_and_rich_text_formats_within_scope_are_preserved() {
    let snapshot = ClipboardSnapshot::from_read([
        std_ok(cf::HDROP, b"dropfiles"),
        reg_ok("Preferred DropEffect", &[1, 0, 0, 0]),
        reg_ok("HTML Format", b"<b>hi</b>"),
        reg_ok("Rich Text Format", b"{\\rtf1 hi}"),
    ]);
    let ClipboardSnapshot::Contents(contents) = snapshot else {
        panic!("expected complete snapshot, got {snapshot:?}");
    };
    assert_eq!(contents.entries.len(), 4);
}

#[test]
fn unsupported_or_unreadable_formats_yield_partial_when_restorable_data_remains() {
    let snapshot = ClipboardSnapshot::from_read([
        std_ok(cf::UNICODETEXT, &encode_utf16_nul("keep")),
        std_missing(cf::ENHMETAFILE),
        reg_missing("CustomAppBinaryBlob"),
        reg_missing("HTML Format"),
    ]);
    let ClipboardSnapshot::Partial(contents) = snapshot else {
        panic!("expected partial snapshot, got {snapshot:?}");
    };
    assert_eq!(contents.entries.len(), 1);
    assert_eq!(
        contents.entries[0].format,
        ClipboardFormat::Standard(cf::UNICODETEXT)
    );
}

#[test]
fn non_empty_clipboard_with_no_restorable_formats_is_unreadable() {
    for observed in [
        vec![std_missing(cf::BITMAP)],
        vec![std_missing(cf::ENHMETAFILE), std_missing(cf::METAFILEPICT)],
        vec![std_missing(cf::OWNERDISPLAY)],
        vec![std_missing(cf::PRIVATE_FIRST)],
        vec![reg_missing("CustomAppPrivateFormat")],
        vec![std_missing(cf::UNICODETEXT)],
    ] {
        let snapshot = ClipboardSnapshot::from_read(observed);
        assert_eq!(snapshot, ClipboardSnapshot::Unreadable);
        assert_eq!(snapshot.readable(), None);
    }
}

#[test]
fn format_classification_and_registered_range_match_windows_rules() {
    assert!(!is_registered_format_id(cf::UNICODETEXT));
    assert!(!is_registered_format_id(cf::GDIOBJ_LAST));
    assert!(is_registered_format_id(cf::REGISTERED_FIRST));
    assert!(is_registered_format_id(cf::REGISTERED_LAST));
    assert!(!is_registered_format_id(cf::REGISTERED_LAST + 1));

    assert_eq!(
        classify_format(&ClipboardFormat::Standard(cf::BITMAP), false, true),
        FormatDisposition::Synthesized
    );
    assert_eq!(
        classify_format(&ClipboardFormat::Standard(cf::BITMAP), false, false),
        FormatDisposition::Unsupported
    );
    assert!(should_read_format(
        &ClipboardFormat::Registered("html format".to_owned()),
        false,
        false
    ));
    assert!(!should_read_format(
        &ClipboardFormat::Standard(cf::TEXT),
        true,
        false
    ));
    assert!(should_read_format(
        &ClipboardFormat::Standard(cf::TEXT),
        false,
        false
    ));
}

#[test]
fn utf16_nul_encoding_handles_empty_cjk_and_surrogate_pair_emoji() {
    assert_eq!(encode_utf16_nul(""), [0x00, 0x00]);
    let encoded = encode_utf16_nul("你😀\n");
    let units: Vec<u16> = encoded
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect();
    assert_eq!(units, [0x4F60, 0xD83D, 0xDE00, 0x000A, 0x0000]);
}
