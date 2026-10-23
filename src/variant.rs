//! Variant folders: the context files a trial runs with.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use crate::error::VariantError;

/// Largest accepted file, in bytes (inclusive).
pub const MAX_FILE_BYTES: u64 = 1_048_576;
/// Largest accepted number of files in one variant folder.
pub const MAX_FILES: usize = 1_000;

/// Which set of context files a trial runs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Variant {
    None,
    Baseline,
    Candidate,
}

/// Files of a variant folder, keyed by `/`-separated path relative to its root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VariantFiles {
    pub files: BTreeMap<String, Vec<u8>>,
}

/// One manifest row: a file's relative path, sha256 (lowercase hex) and size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// Loads every regular file under `root` into memory.
///
/// Symlinks (including a symlinked `root`), entries that are neither regular
/// files nor directories, non-UTF-8 names, files over [`MAX_FILE_BYTES`] and
/// folders with more than [`MAX_FILES`] files are rejected. Errors name the
/// offending path relative to `root`.
pub fn load_folder(root: &Path) -> Result<VariantFiles, VariantError> {
    load_folder_limited(root, MAX_FILES, u64::MAX, false)
}

/// [`load_folder`] with caller-chosen limits on file count and total bytes.
pub(crate) fn load_folder_limited(
    root: &Path,
    max_files: usize,
    max_total_bytes: u64,
    reject_hard_links: bool,
) -> Result<VariantFiles, VariantError> {
    let root_meta = fs::symlink_metadata(root).map_err(|source| VariantError::RootIo {
        path: root.display().to_string(),
        source,
    })?;
    if !root_meta.file_type().is_dir() {
        return Err(VariantError::RootNotDirectory(root.display().to_string()));
    }

    let mut files = BTreeMap::new();
    let mut total_bytes: u64 = 0;
    let mut pending: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        let mut entries = Vec::new();
        let read = fs::read_dir(&dir).map_err(|source| io_error(&prefix, source))?;
        for entry in read {
            let entry = entry.map_err(|source| io_error(&prefix, source))?;
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                return Err(VariantError::NonUtf8(join(
                    &prefix,
                    &name.to_string_lossy(),
                )));
            };
            let key = join(&prefix, name_str);
            if check_component(name_str).is_err() {
                return Err(VariantError::UnsafePath(key));
            }
            entries.push((key, entry.path()));
        }
        entries.sort();

        let mut subdirs = Vec::new();
        for (key, path) in entries {
            let meta = fs::symlink_metadata(&path).map_err(|source| io_error(&key, source))?;
            let kind = meta.file_type();
            if kind.is_symlink() {
                return Err(VariantError::Symlink(key));
            } else if kind.is_dir() {
                subdirs.push((path, key));
            } else if kind.is_file() {
                if files.len() >= max_files {
                    return Err(VariantError::TooManyFiles { path: key });
                }
                let contents = read_bounded(&path, &key, &meta, reject_hard_links)?;
                total_bytes = total_bytes.saturating_add(contents.len() as u64);
                if total_bytes > max_total_bytes {
                    return Err(VariantError::TotalTooLarge { path: key });
                }
                files.insert(key, contents);
            } else {
                return Err(VariantError::NotRegular(key));
            }
        }
        // Reverse so the stack visits subdirectories in sorted order.
        pending.extend(subdirs.into_iter().rev());
    }
    Ok(VariantFiles { files })
}

fn read_bounded(
    path: &Path,
    key: &str,
    meta: &fs::Metadata,
    reject_hard_links: bool,
) -> Result<Vec<u8>, VariantError> {
    if meta.len() > MAX_FILE_BYTES {
        return Err(VariantError::TooLarge {
            path: key.to_string(),
            bytes: meta.len(),
        });
    }
    let file = fs::File::open(path).map_err(|source| io_error(key, source))?;
    let opened = file.metadata().map_err(|source| io_error(key, source))?;
    #[cfg(unix)]
    if reject_hard_links {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || opened.nlink() != 1 {
            return Err(VariantError::HardLink(key.to_string()));
        }
    }
    #[cfg(not(unix))]
    let _ = reject_hard_links;
    if !opened.file_type().is_file() || !same_file(meta, &opened) {
        return Err(VariantError::Changed {
            path: key.to_string(),
        });
    }
    let mut contents = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut contents)
        .map_err(|source| io_error(key, source))?;
    if contents.len() as u64 > MAX_FILE_BYTES {
        return Err(VariantError::TooLarge {
            path: key.to_string(),
            bytes: contents.len() as u64,
        });
    }
    Ok(contents)
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_a: &fs::Metadata, _b: &fs::Metadata) -> bool {
    true
}

fn io_error(key: &str, source: std::io::Error) -> VariantError {
    let path = if key.is_empty() { "." } else { key };
    VariantError::Io {
        path: path.to_string(),
        source,
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

fn check_component(name: &str) -> Result<(), ()> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        Err(())
    } else {
        Ok(())
    }
}

impl VariantFiles {
    /// Keeps only files whose relative path matches one of `globs`.
    ///
    /// `*` stays within one path segment and `**` crosses directories.
    /// Globs come from assistant adapters; an invalid one matches nothing.
    pub fn filtered(&self, globs: &[&str]) -> VariantFiles {
        let mut builder = GlobSetBuilder::new();
        for glob in globs {
            match GlobBuilder::new(glob).literal_separator(true).build() {
                Ok(g) => {
                    builder.add(g);
                }
                Err(err) => debug_assert!(false, "invalid native glob {glob:?}: {err}"),
            }
        }
        let Ok(set) = builder.build() else {
            return VariantFiles::default();
        };
        VariantFiles {
            files: self
                .files
                .iter()
                .filter(|(path, _)| set.is_match(path.as_str()))
                .map(|(path, contents)| (path.clone(), contents.clone()))
                .collect(),
        }
    }

    /// Lists every file with its sha256 and size, sorted by path.
    pub fn manifest(&self) -> Vec<FileEntry> {
        self.files
            .iter()
            .map(|(path, contents)| FileEntry {
                path: path.clone(),
                sha256: Sha256::digest(contents)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
                bytes: contents.len() as u64,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, rel: &str, contents: &[u8]) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn files(pairs: &[(&str, &[u8])]) -> VariantFiles {
        VariantFiles {
            files: pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_vec()))
                .collect(),
        }
    }

    #[test]
    fn loads_nested_paths() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "AGENTS.md", b"agents");
        write(dir.path(), ".github/copilot-instructions.md", b"copilot");
        let loaded = load_folder(dir.path()).unwrap();
        let keys: Vec<&str> = loaded.files.keys().map(String::as_str).collect();
        assert_eq!(keys, [".github/copilot-instructions.md", "AGENTS.md"]);
        assert_eq!(loaded.files["AGENTS.md"], b"agents");
        assert_eq!(loaded.files[".github/copilot-instructions.md"], b"copilot");
    }

    #[test]
    fn empty_folder_loads_no_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("empty")).unwrap();
        assert!(load_folder(dir.path()).unwrap().files.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.txt", b"outside");
        write(dir.path(), "AGENTS.md", b"agents");
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            dir.path().join("CLAUDE.md"),
        )
        .unwrap();
        let err = load_folder(dir.path()).unwrap_err();
        assert!(
            matches!(err, VariantError::Symlink(ref p) if p == "CLAUDE.md"),
            "{err:?}"
        );
        assert!(err.to_string().contains("CLAUDE.md"));
        assert!(!err.to_string().contains("outside"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_directory() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "skills/x/SKILL.md", b"outside");
        fs::create_dir(dir.path().join(".claude")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("skills"),
            dir.path().join(".claude/skills"),
        )
        .unwrap();
        let err = load_folder(dir.path()).unwrap_err();
        assert!(
            matches!(err, VariantError::Symlink(ref p) if p == ".claude/skills"),
            "{err:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_root() {
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "real/AGENTS.md", b"agents");
        let link = outside.path().join("link");
        std::os::unix::fs::symlink(outside.path().join("real"), &link).unwrap();
        let err = load_folder(&link).unwrap_err();
        assert!(matches!(err, VariantError::RootNotDirectory(_)), "{err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_socket() {
        let dir = tempfile::tempdir().unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(dir.path().join("sock")).unwrap();
        let err = load_folder(dir.path()).unwrap_err();
        assert!(
            matches!(err, VariantError::NotRegular(ref p) if p == "sock"),
            "{err:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rejects_non_utf8_name() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        let name = OsStr::from_bytes(b"bad\xff.md");
        if fs::write(dir.path().join("sub").join(name), b"x").is_err() {
            eprintln!("filesystem rejects non-UTF-8 names; skipping");
            return;
        }
        let err = load_folder(dir.path()).unwrap_err();
        assert!(
            matches!(err, VariantError::NonUtf8(ref p) if p == "sub/bad\u{fffd}.md"),
            "{err:?}"
        );
    }

    #[test]
    fn rejects_file_over_1mib() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "AGENTS.md", &vec![b'a'; 1_048_576]);
        let loaded = load_folder(dir.path()).unwrap();
        assert_eq!(loaded.files["AGENTS.md"].len(), 1_048_576);

        write(dir.path(), "big/CLAUDE.md", &vec![b'a'; 1_048_577]);
        let err = load_folder(dir.path()).unwrap_err();
        assert!(
            matches!(err, VariantError::TooLarge { ref path, bytes } if path == "big/CLAUDE.md" && bytes == 1_048_577),
            "{err:?}"
        );
        assert!(err.to_string().contains("big/CLAUDE.md"));
    }

    #[test]
    fn rejects_more_than_1000_files() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..1000 {
            write(dir.path(), &format!("d/{i:04}.md"), b"x");
        }
        assert_eq!(load_folder(dir.path()).unwrap().files.len(), 1000);

        write(dir.path(), "d/1000.md", b"x");
        let err = load_folder(dir.path()).unwrap_err();
        assert!(matches!(err, VariantError::TooManyFiles { .. }), "{err:?}");
        assert!(err.to_string().contains("d/"), "{err}");
    }

    #[test]
    fn rejects_unsafe_components() {
        for bad in ["", ".", "..", "a\\b"] {
            assert!(check_component(bad).is_err(), "{bad:?}");
        }
        assert!(check_component(".github").is_ok());
    }

    #[test]
    fn filter_keeps_native_paths_only() {
        let all = files(&[
            ("AGENTS.md", b"a"),
            ("CLAUDE.md", b"c"),
            ("docs/AGENTS.md", b"d"),
        ]);
        let kept = all.filtered(&["AGENTS.md"]);
        let keys: Vec<&str> = kept.files.keys().map(String::as_str).collect();
        assert_eq!(keys, ["AGENTS.md"]);
    }

    #[test]
    fn filter_double_star_crosses_directories() {
        let all = files(&[
            (".claude/skills/x/SKILL.md", b"s"),
            (".claude/skills/x/ref/notes.md", b"n"),
            (".claude/settings.json", b"{}"),
            (".github/copilot-instructions.md", b"g"),
        ]);
        let kept = all.filtered(&[".claude/skills/**", ".github/*.md"]);
        let keys: Vec<&str> = kept.files.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                ".claude/skills/x/SKILL.md",
                ".claude/skills/x/ref/notes.md",
                ".github/copilot-instructions.md",
            ]
        );
        let star = all.filtered(&[".claude/*"]);
        let keys: Vec<&str> = star.files.keys().map(String::as_str).collect();
        assert_eq!(keys, [".claude/settings.json"]);
    }

    #[test]
    fn manifest_hashes_are_sha256_hex() {
        let manifest = files(&[("b.md", b"abc"), ("a.md", b"")]).manifest();
        let paths: Vec<&str> = manifest.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["a.md", "b.md"]);
        for entry in &manifest {
            assert_eq!(entry.sha256.len(), 64);
            assert!(
                entry
                    .sha256
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
            );
        }
        assert_eq!(
            manifest[0].sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(manifest[0].bytes, 0);
        assert_eq!(
            manifest[1].sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(manifest[1].bytes, 3);
    }

    #[test]
    fn variant_uses_lowercase_names() {
        use serde::de::IntoDeserializer;
        use serde::de::value::{Error, StrDeserializer};
        for (name, want) in [
            ("none", Variant::None),
            ("baseline", Variant::Baseline),
            ("candidate", Variant::Candidate),
        ] {
            let de: StrDeserializer<'_, Error> = name.into_deserializer();
            assert_eq!(Variant::deserialize(de).unwrap(), want);
        }
        let de: StrDeserializer<'_, Error> = "Candidate".into_deserializer();
        assert!(Variant::deserialize(de).is_err());
    }
}
