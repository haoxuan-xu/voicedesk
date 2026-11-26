use std::env::{self, consts::EXE_SUFFIX};
use std::fs;
use std::path::PathBuf;

use llm_local::SubprocessCommand;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = env::temp_dir().join(format!(
            "llm-local-subprocess-command-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn subprocess_command_in_dir_finds_only_existing_files_with_platform_suffix() {
    let dir = TempDir::new("in-dir");
    let file = dir.0.join(format!("helper{EXE_SUFFIX}"));
    fs::write(&file, b"").unwrap();
    fs::create_dir(dir.0.join(format!("folder{EXE_SUFFIX}"))).unwrap();

    assert_eq!(
        SubprocessCommand::in_dir(&dir.0, "helper"),
        Some(SubprocessCommand::new(&file))
    );
    assert_eq!(SubprocessCommand::in_dir(&dir.0, "missing"), None);
    assert_eq!(SubprocessCommand::in_dir(&dir.0, "folder"), None);

    #[cfg(windows)]
    {
        fs::write(dir.0.join("without-suffix"), b"").unwrap();
        assert_eq!(SubprocessCommand::in_dir(&dir.0, "without-suffix"), None);
    }
}
