//! Fails on any number in source that is not registered in its package's `source-numbers.json`:
//! tuning values belong in the configuration file of the package they tune. It does not catch
//! choices made without a number.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Numbers allowed anywhere: they count, index, or compare, and tune nothing.
const STRUCTURAL: &[&str] = &["0", "1", "2", "0.0", "1.0"];

/// Package-local registry filename beside each package's `Cargo.toml`.
const REGISTRY_FILE: &str = "source-numbers.json";

/// The folder of the desktop app's own Rust package, relative to the repository.
const APP_PACKAGE: &str = "apps/desktop/src-tauri";

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PackageRegistry {
    /// Reference tables relative to the package root: data, not code. Every number in them
    /// is a code point, a key code the system defines, or a table entry.
    #[serde(default)]
    data_files: Vec<String>,
    /// Test-only modules under `src/` relative to the package root whose test fixtures and
    /// constants are exempt from production number registration.
    #[serde(default)]
    test_files: Vec<String>,
    /// Non-structural numbers that are facts rather than tuning values. Each number is
    /// allowed only in the file it is registered for.
    #[serde(default)]
    facts: Vec<Fact>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fact {
    file: String,
    number: String,
    why: String,
}

struct Package {
    dir: PathBuf,
    registry: PackageRegistry,
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn repository_dir() -> PathBuf {
    crates_dir().parent().unwrap().to_path_buf()
}

/// `path` relative to the crates directory, or to the repository when it is outside the
/// crates, with forward slashes.
fn relative(path: &Path) -> String {
    path.strip_prefix(crates_dir())
        .or_else(|_| path.strip_prefix(repository_dir()))
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn package_relative(package_dir: &Path, path: &Path) -> String {
    path.strip_prefix(package_dir)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn is_package_source_path(file: &str) -> bool {
    file.starts_with("src/")
        && !file.contains('\\')
        && !file
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

fn is_package_test_path(file: &str) -> bool {
    if !is_package_source_path(file) || !file.ends_with(".rs") {
        return false;
    }
    let parts: Vec<&str> = file.split('/').collect();
    let file_name = parts.last().copied().unwrap_or_default();
    let dir_parts = &parts[1..parts.len() - 1];
    file_name == "tests.rs"
        || file_name.ends_with("_tests.rs")
        || dir_parts
            .iter()
            .any(|dir| *dir == "tests" || dir.ends_with("_tests"))
}

fn load_registry(package_dir: &Path) -> PackageRegistry {
    let path = package_dir.join(REGISTRY_FILE);
    if !path.exists() {
        return PackageRegistry::default();
    }
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", relative(&path)));
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("invalid {}: {err}", relative(&path)))
}

fn packages() -> Vec<Package> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(crates_dir()).unwrap() {
        let dir = entry.unwrap().path();
        if dir.join("src").is_dir() {
            dirs.push(dir);
        }
    }
    dirs.sort();
    dirs.push(repository_dir().join(APP_PACKAGE));
    dirs.into_iter()
        .map(|dir| {
            let registry = load_registry(&dir);
            Package { dir, registry }
        })
        .collect()
}

fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            source_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Source with comments, strings and character literals blanked out.
fn code_only(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < chars.len() {
        let (c, next) = (chars[i], chars.get(i + 1).copied());
        let raw_start = (c == 'r' || (c == 'b' && next == Some('r')))
            && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'));
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push(' ');
        } else if raw_start && raw_string_len(&chars[i..]).is_some() {
            i += raw_string_len(&chars[i..]).unwrap_or(1);
            out.push(' ');
        } else if c == '"' {
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                i += if chars[i] == '\\' { 2 } else { 1 };
            }
            i += 1;
            out.push(' ');
        } else if c == '\'' && (chars.get(i + 2) == Some(&'\'') || next == Some('\\')) {
            i += 1;
            while i < chars.len() && chars[i] != '\'' {
                i += if chars[i] == '\\' { 2 } else { 1 };
            }
            i += 1;
            out.push(' ');
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// The length of the raw string literal (`r"…"`, `r#"…"#`, `br"…"`) at the start of `chars`,
/// or `None` when there is none.
fn raw_string_len(chars: &[char]) -> Option<usize> {
    let mut i = usize::from(chars.first() == Some(&'b'));
    if chars.get(i) != Some(&'r') {
        return None;
    }
    i += 1;
    let hashes = chars[i..].iter().take_while(|c| **c == '#').count();
    i += hashes;
    if chars.get(i) != Some(&'"') {
        return None;
    }
    i += 1;
    while i < chars.len() {
        if chars[i] == '"'
            && chars[i + 1..]
                .iter()
                .take(hashes)
                .filter(|c| **c == '#')
                .count()
                == hashes
        {
            return Some(i + 1 + hashes);
        }
        i += 1;
    }
    Some(chars.len())
}

/// The numbers written in `code`, without digit separators and type suffixes.
fn numbers(code: &str) -> Vec<String> {
    let chars: Vec<char> = code.chars().collect();
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let starts_number = chars[i].is_ascii_digit()
            && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'));
        if !starts_number {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
            i += 1;
        }
        if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
        }
        let mut text: String = chars[start..i].iter().filter(|c| **c != '_').collect();
        for suffix in [
            "usize", "u128", "u64", "u32", "u16", "u8", "i64", "i32", "f64", "f32",
        ] {
            if let Some(stripped) = text.strip_suffix(suffix) {
                text = stripped.to_owned();
                break;
            }
        }
        found.push(text);
    }
    found
}

#[test]
fn every_number_in_source_is_structural_or_a_registered_fact() {
    let packages = packages();
    let app_dir = repository_dir().join(APP_PACKAGE);
    let mut crate_files = 0;
    let mut app_files = 0;
    let mut problems = BTreeSet::new();

    for package in &packages {
        let mut files = Vec::new();
        source_files(&package.dir.join("src"), &mut files);
        if package.dir == app_dir {
            app_files += files.len();
        } else {
            crate_files += files.len();
        }
        for path in files {
            let local = package_relative(&package.dir, &path);
            if package
                .registry
                .data_files
                .iter()
                .chain(package.registry.test_files.iter())
                .any(|file| file == &local)
            {
                continue;
            }
            for number in numbers(&code_only(&fs::read_to_string(&path).unwrap())) {
                let allowed = STRUCTURAL.contains(&number.as_str())
                    || package
                        .registry
                        .facts
                        .iter()
                        .any(|fact| fact.file == local && fact.number == number);
                if !allowed {
                    problems.insert(format!("{}: {number}", relative(&path)));
                }
            }
        }
    }

    assert!(
        crate_files > 40,
        "the source files of the crates were not found"
    );
    assert!(app_files > 0, "the source files of the app were not found");
    assert!(
        problems.is_empty(),
        "numbers in source that are neither configuration nor registered facts (register them in the package's {REGISTRY_FILE}):\n{}",
        problems.into_iter().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn every_registered_fact_says_why_and_is_still_in_use() {
    for package in packages() {
        let registry_path = relative(&package.dir.join(REGISTRY_FILE));
        for fact in &package.registry.facts {
            let display = relative(&package.dir.join(&fact.file));
            assert!(
                fact.why.split_whitespace().count() >= 3,
                "{display} {}: say why it is a fact",
                fact.number
            );
            let path = package.dir.join(&fact.file);
            let used = fs::read_to_string(&path).is_ok_and(|source| {
                numbers(&code_only(&source))
                    .iter()
                    .any(|n| n == &fact.number)
            });
            assert!(
                used,
                "{display} no longer contains {}: remove it from {registry_path}",
                fact.number
            );
        }
    }
}

#[test]
fn the_scanner_sees_numbers_and_ignores_comments_and_text() {
    let code = code_only(
        "let a = 1_024; // 99 in a comment\nlet b = \"7 in text\"; let c = 'x'; let d = 0.75f32;",
    );
    assert_eq!(numbers(&code), ["1024", "0.75"]);
    assert_eq!(
        numbers("for i in 3..=5 { x.max(12) } let name2 = y3;"),
        ["3", "5", "12"]
    );
}

#[test]
fn the_scanner_ignores_block_comments_and_raw_strings_but_not_the_code_around_them() {
    let code = code_only(
        "let a = 5; /* 11 /* 12 */ 13 */ let b = r\"14\"; let c = r#\"15 \" 16\"#; let d = br\"17\"; let e = 6;",
    );
    assert_eq!(numbers(&code), ["5", "6"]);
    assert_eq!(numbers(&code_only("let r = 3; let br = 4;")), ["3", "4"]);
}

#[test]
fn a_number_registered_for_one_file_is_not_allowed_in_another_of_the_same_name() {
    let mut registered = Vec::new();
    for package in packages() {
        let registry_path = relative(&package.dir.join(REGISTRY_FILE));
        for file in package
            .registry
            .facts
            .iter()
            .map(|fact| fact.file.as_str())
            .chain(package.registry.data_files.iter().map(String::as_str))
            .chain(package.registry.test_files.iter().map(String::as_str))
        {
            assert!(
                is_package_source_path(file),
                "{registry_path}: {file}: register paths under src/ relative to the package"
            );
            registered.push(file.to_owned());
        }
    }
    assert!(!registered.is_empty(), "no registered entries were loaded");
    assert!(!registered.iter().any(|file| file == "speech_scorer.rs"));
}

#[test]
fn every_registered_test_file_exists_and_is_a_test_module() {
    assert!(!is_package_test_path("src/runtime/shortcuts.rs"));
    assert!(!is_package_test_path("src/capsule/mod.rs"));
    assert!(!is_package_test_path("src/tests_helper.rs"));
    assert!(is_package_test_path("src/capsule/tests.rs"));
    assert!(is_package_test_path("src/runtime/mode_tests.rs"));
    assert!(is_package_test_path("src/runtime/mode_tests/support.rs"));

    let mut total = 0;
    for package in packages() {
        let registry_path = relative(&package.dir.join(REGISTRY_FILE));
        for file in &package.registry.test_files {
            assert!(
                is_package_test_path(file),
                "{registry_path}: {file}: testFiles may only list test modules under src/"
            );
            assert!(
                package.dir.join(file).is_file(),
                "{registry_path}: {file}: registered test file does not exist"
            );
            total += 1;
        }
    }
    assert!(total > 0, "expected registered test files");
}
