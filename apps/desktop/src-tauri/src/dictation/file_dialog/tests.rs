use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-file-dialog-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn join(&self, part: &str) -> PathBuf {
        self.0.join(part)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ensure_file_name_extension_appends_and_deduplicates_case_insensitively() {
    assert_eq!(
        ensure_file_name_extension("voicedeck-20260501-140509", "wav"),
        "voicedeck-20260501-140509.wav"
    );
    assert_eq!(
        ensure_file_name_extension("voicedeck-20260501-140509.wav", "wav"),
        "voicedeck-20260501-140509.wav"
    );
    assert_eq!(
        ensure_file_name_extension("voicedeck-20260501-140509.WAV", ".wav"),
        "voicedeck-20260501-140509.WAV"
    );
    assert_eq!(
        ensure_file_name_extension("release-v1.2", "zip"),
        "release-v1.2.zip"
    );
    assert_eq!(
        ensure_file_name_extension("trailing-dot.", "txt"),
        "trailing-dot.txt"
    );
}

#[test]
fn ensure_file_extension_restores_deleted_extension_without_clobbering_dots_in_stem() {
    assert_eq!(
        ensure_file_extension(PathBuf::from("/tmp/recording"), "wav"),
        PathBuf::from("/tmp/recording.wav")
    );
    assert_eq!(
        ensure_file_extension(PathBuf::from("/tmp/recording.wav"), "wav"),
        PathBuf::from("/tmp/recording.wav")
    );
    assert_eq!(
        ensure_file_extension(PathBuf::from("/tmp/recording.WAV"), "wav"),
        PathBuf::from("/tmp/recording.WAV")
    );
    assert_eq!(
        ensure_file_extension(PathBuf::from("/tmp/notes.v2"), "txt"),
        PathBuf::from("/tmp/notes.v2.txt")
    );
    assert_eq!(
        ensure_file_extension(PathBuf::from("/tmp/archive."), "zip"),
        PathBuf::from("/tmp/archive.zip")
    );
    assert_eq!(
        ensure_file_extension(PathBuf::from("/tmp/archive"), ".zip"),
        PathBuf::from("/tmp/archive.zip")
    );
    assert_eq!(
        ensure_file_extension(PathBuf::from("/tmp/dictionary"), "csv"),
        PathBuf::from("/tmp/dictionary.csv")
    );
}

#[test]
fn format_filter_label_includes_wildcard_extension_once() {
    assert_eq!(
        format_filter_label("WAV audio", Some("wav")),
        "WAV audio (*.wav)"
    );
    assert_eq!(
        format_filter_label("Text file", Some(".txt")),
        "Text file (*.txt)"
    );
    assert_eq!(
        format_filter_label("CSV file", Some("csv")),
        "CSV file (*.csv)"
    );
    assert_eq!(
        format_filter_label("ZIP archive (*.zip)", Some("zip")),
        "ZIP archive (*.zip)"
    );
    assert_eq!(format_filter_label("Audio file", None), "Audio file");
}

#[test]
fn format_macos_save_message_combines_title_and_format_without_duplication() {
    assert_eq!(
        format_macos_save_message("Export recording", "WAV audio", Some("wav")),
        "Export recording — WAV audio (.wav)"
    );
    assert_eq!(
        format_macos_save_message("Export text", "Text file (.txt)", Some("txt")),
        "Export text — Text file (.txt)"
    );
    assert_eq!(
        format_macos_save_message("Export history", "ZIP archive", Some("zip")),
        "Export history — ZIP archive (.zip)"
    );
    assert_eq!(
        format_macos_save_message("Export dictionary as CSV", "CSV file", Some("csv")),
        "Export dictionary as CSV — CSV file (.csv)"
    );
    assert_eq!(
        format_macos_save_message("Export", "", Some("wav")),
        "Export — .wav"
    );
}

#[test]
fn pick_save_path_reprompts_with_restored_name_when_appended_extension_collides_with_existing_file()
{
    let folder = TempFolder::new("reprompt-collision");
    let existing = folder.join("notes.txt");
    let other = folder.join("other.txt");
    fs::write(&existing, "keep original").unwrap();
    fs::write(&other, "keep other").unwrap();

    let mut prompts = Vec::new();
    let mut replies = VecDeque::from([
        Ok(Some(folder.join("notes"))),
        Ok(Some(folder.join("other"))),
        Ok(Some(other.clone())),
    ]);
    let picked = tauri::async_runtime::block_on(pick_save_path_with(
        "voicedeck-20260501-120000",
        Some("txt"),
        |prompt| {
            prompts.push(prompt);
            let reply = replies.pop_front().unwrap();
            async move { reply }
        },
    ))
    .unwrap();

    assert_eq!(picked, Some(other));
    assert_eq!(
        prompts,
        vec![
            SaveDialogPrompt {
                directory: None,
                file_name: "voicedeck-20260501-120000.txt".to_owned(),
            },
            SaveDialogPrompt {
                directory: Some(folder.0.clone()),
                file_name: "notes.txt".to_owned(),
            },
            SaveDialogPrompt {
                directory: Some(folder.0.clone()),
                file_name: "other.txt".to_owned(),
            },
        ]
    );

    let mut cancel_prompts = Vec::new();
    let mut cancel_replies = VecDeque::from([Ok(Some(folder.join("notes"))), Ok(None)]);
    let cancelled = tauri::async_runtime::block_on(pick_save_path_with(
        "voicedeck-20260501-120000.txt",
        Some("txt"),
        |prompt| {
            cancel_prompts.push(prompt);
            let reply = cancel_replies.pop_front().unwrap();
            async move { reply }
        },
    ))
    .unwrap();

    assert_eq!(cancelled, None);
    assert_eq!(cancel_prompts.len(), 2);
    assert_eq!(
        cancel_prompts[1],
        SaveDialogPrompt {
            directory: Some(folder.0.clone()),
            file_name: "notes.txt".to_owned(),
        }
    );
    assert_eq!(fs::read_to_string(&existing).unwrap(), "keep original");

    let mut fresh_prompts = Vec::new();
    let fresh = tauri::async_runtime::block_on(pick_save_path_with(
        "voicedeck-20260501-120000.zip",
        Some("zip"),
        |prompt| {
            fresh_prompts.push(prompt);
            let target = folder.join("brand-new");
            async move { Ok(Some(target)) }
        },
    ))
    .unwrap();
    assert_eq!(fresh, Some(folder.join("brand-new.zip")));
    assert_eq!(fresh_prompts.len(), 1);

    let mut direct_prompts = Vec::new();
    let direct = tauri::async_runtime::block_on(pick_save_path_with(
        "voicedeck-20260501-120000.txt",
        Some("txt"),
        |prompt| {
            direct_prompts.push(prompt);
            let target = existing.clone();
            async move { Ok(Some(target)) }
        },
    ))
    .unwrap();
    assert_eq!(direct, Some(existing));
    assert_eq!(direct_prompts.len(), 1);

    #[cfg(unix)]
    {
        let link = folder.join("dangling.wav");
        std::os::unix::fs::symlink(folder.join("missing-target.wav"), &link).unwrap();
        let mut link_prompts = Vec::new();
        let mut link_replies = VecDeque::from([Ok(Some(folder.join("dangling"))), Ok(None)]);
        let result = tauri::async_runtime::block_on(pick_save_path_with(
            "voicedeck-20260501-120000",
            Some("wav"),
            |prompt| {
                link_prompts.push(prompt);
                let reply = link_replies.pop_front().unwrap();
                async move { reply }
            },
        ))
        .unwrap();
        assert_eq!(result, None);
        assert_eq!(link_prompts.len(), 2);
        assert_eq!(link_prompts[1].file_name, "dangling.wav");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_uttype_resolves_for_wav_txt_and_zip() {
    for ext in ["wav", "txt", "zip", "csv"] {
        assert!(
            macos::uttype_for_extension(ext).is_some(),
            "expected system UTType for .{ext}"
        );
    }
}
