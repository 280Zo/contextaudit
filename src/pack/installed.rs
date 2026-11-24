//! Packs the user installed with `contextaudit pack add`, kept in
//! `<cache root>/installed-packs/<name>/`. None ship with the program.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use super::cache::{cache_io, cache_root, cache_root_from, ensure_dir};
use super::securityeval::{self, run_git};
use super::{MAX_PACK_BYTES, MAX_PACK_FILES, load_pack, safe_file_ref};
use crate::error::PackError;

/// Folder under the cache root that holds the installed packs.
pub const DIR: &str = "installed-packs";
/// Where an installed pack records its source; ignored when loading the pack.
pub const RECORD_FILE: &str = ".contextaudit-source.toml";
const MAX_NAME_LEN: usize = 32;

/// One installed pack, as recorded when it was added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPack {
    pub name: String,
    pub dir: PathBuf,
    pub source: String,
    pub commit: Option<String>,
    /// RFC 3339, UTC.
    pub added: String,
}

impl InstalledPack {
    /// The source, safe to print to a terminal.
    pub fn shown_source(&self) -> String {
        crate::trial::sanitize(&self.source)
    }

    /// The folder, safe to print to a terminal.
    pub fn shown_dir(&self) -> String {
        crate::trial::sanitize(&self.dir.display().to_string())
    }

    /// The commit, or `-` for a folder, safe to print to a terminal.
    pub fn shown_commit(&self) -> String {
        self.commit
            .as_deref()
            .map_or_else(|| "-".to_owned(), crate::trial::sanitize)
    }

    /// When it was added, safe to print to a terminal.
    pub fn shown_added(&self) -> String {
        crate::trial::sanitize(&self.added)
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    added: String,
}

/// `^[a-z0-9][a-z0-9-]{0,31}$`: a name that is safe as a folder name.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.len() <= MAX_NAME_LEN
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The installed-packs folder, created when missing.
fn root() -> Result<PathBuf, PackError> {
    let root = cache_root()?.join(DIR);
    ensure_dir(&root)?;
    Ok(root)
}

/// The installed-packs folder, without creating anything.
fn existing_root() -> Result<PathBuf, PackError> {
    Ok(cache_root_from(|name| std::env::var_os(name))?.join(DIR))
}

/// The folder of the installed pack `name`, if there is one. Never downloads
/// and creates nothing.
pub fn find(name: &str) -> Result<Option<PathBuf>, PackError> {
    if !valid_name(name) {
        return Ok(None);
    }
    let dir = existing_root()?.join(name);
    let is_dir = std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir());
    Ok(is_dir.then_some(dir))
}

/// Every installed pack, sorted by name. Creates nothing.
pub fn list() -> Result<Vec<InstalledPack>, PackError> {
    let root = existing_root()?;
    if !std::fs::symlink_metadata(&root).is_ok_and(|meta| meta.is_dir()) {
        return Ok(Vec::new());
    }
    let mut packs = Vec::new();
    for entry in std::fs::read_dir(&root).map_err(cache_io("read", &root))? {
        let entry = entry.map_err(cache_io("read", &root))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let dir = entry.path();
        // Temporary folders start with '.', which no valid name does.
        if !valid_name(&name) || !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let record = read_record(&dir);
        packs.push(InstalledPack {
            name,
            source: record
                .as_ref()
                .map_or_else(|| "(source not recorded)".to_owned(), |r| r.source.clone()),
            commit: record.as_ref().and_then(|r| r.commit.clone()),
            added: record.map(|r| r.added).unwrap_or_default(),
            dir,
        });
    }
    packs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(packs)
}

fn read_record(dir: &Path) -> Option<Record> {
    let path = dir.join(RECORD_FILE);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    toml::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Deletes the installed pack `name`; only ever inside the installed packs.
pub fn remove(name: &str) -> Result<(), PackError> {
    if !valid_name(name) {
        return Err(PackError::InvalidPackName(name.to_owned()));
    }
    let root = existing_root()?;
    let dir = root.join(name);
    if std::fs::symlink_metadata(&dir).is_err() {
        return Err(PackError::NotInstalled(name.to_owned()));
    }
    // Move it aside first, so a failed delete never leaves half a pack.
    let work = work_dir(&root)?;
    let aside = work.path().join("old");
    std::fs::rename(&dir, &aside).map_err(cache_io("move aside", &dir))?;
    work.close().map_err(cache_io("delete", &aside))
}

enum Source<'a> {
    Folder(&'a Path),
    Git {
        url: &'a str,
        protocol: &'static str,
        subfolder: Option<&'a str>,
    },
}

/// Accepted git URL prefixes and the git transport each may use.
const GIT_PREFIXES: [(&str, &str); 4] = [
    ("https://", "https"),
    ("ssh://", "ssh"),
    ("git@", "ssh"),
    ("file://", "file"),
];

fn parse_source(source: &str) -> Result<Source<'_>, PackError> {
    let path = Path::new(source);
    if std::fs::symlink_metadata(path).is_ok() {
        return Ok(Source::Folder(path));
    }
    let (url, subfolder) = match source.split_once('#') {
        Some((url, sub)) => (url, Some(sub)),
        None => (source, None),
    };
    let Some((prefix, protocol)) = GIT_PREFIXES
        .iter()
        .find(|(prefix, _)| url.starts_with(prefix))
    else {
        return Err(PackError::BadPackSource(
            "give an existing folder or a git URL starting with https://, ssh://, git@ or file://",
        ));
    };
    let rest = &url[prefix.len()..];
    if rest.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(PackError::BadPackSource(
            "the URL is empty or holds spaces or control characters",
        ));
    }
    if rest.starts_with('-') || url.contains("@-") {
        return Err(PackError::BadPackSource("the host must not start with '-'"));
    }
    // A bare user (`git@host:x`, `ssh://git@host/x`) is fine; a password is not.
    let authority = rest.split('/').next().unwrap_or_default();
    let has_password = authority
        .rfind('@')
        .is_some_and(|at| authority[..at].contains(':'));
    if has_password || (*protocol == "https" && authority.contains('@')) {
        return Err(PackError::BadPackSource(
            "a URL holding a user name or password is refused; use a git credential helper",
        ));
    }
    if let Some(sub) = subfolder {
        check_subfolder(sub)?;
    }
    Ok(Source::Git {
        url,
        protocol,
        subfolder,
    })
}

/// A subfolder is relative and has no empty, `.` or `..` part.
fn check_subfolder(sub: &str) -> Result<(), PackError> {
    if sub.starts_with('/') || Path::new(sub).is_absolute() {
        return Err(PackError::BadSubfolder("it must be a relative path"));
    }
    if !safe_file_ref(sub) {
        return Err(PackError::BadSubfolder(
            "it must not be empty or hold empty, '.' or '..' parts",
        ));
    }
    Ok(())
}

/// Installs the pack at `source`: an existing folder, or a git URL with an
/// optional `#<subfolder>`. The pack is validated before it is moved into
/// place; an existing install is replaced only with `force`.
pub fn add(source: &str, force: bool) -> Result<InstalledPack, PackError> {
    let parsed = parse_source(source)?;
    let root = root()?;
    // Dropping `work` deletes the clone, the staged copy and any old install.
    let work = work_dir(&root)?;
    let (src, commit, recorded) = match parsed {
        Source::Folder(path) => {
            // `copy_tree` refuses a symlinked folder; this only names it.
            let canonical = std::fs::canonicalize(path).map_err(cache_io("read", path))?;
            (path.to_path_buf(), None, canonical.display().to_string())
        }
        Source::Git {
            url,
            protocol,
            subfolder,
        } => {
            let clone = work.path().join("clone");
            let commit = clone_at(url, protocol, &clone)?;
            let src = match subfolder {
                Some(sub) => inside_clone(&clone, sub)?,
                None => clone,
            };
            (src, Some(commit), source.to_owned())
        }
    };

    let stage = work.path().join("pack");
    copy_tree(&src, &stage)?;
    let pack = load_pack(&stage)?;
    if !valid_name(&pack.name) {
        return Err(PackError::InvalidPackName(pack.name));
    }
    if pack.name == securityeval::NAME {
        return Err(PackError::ReservedPackName(pack.name));
    }
    let dest = root.join(&pack.name);
    let exists = std::fs::symlink_metadata(&dest).is_ok();
    if exists && !force {
        return Err(PackError::AlreadyInstalled(pack.name));
    }
    let record = Record {
        source: recorded,
        commit,
        added: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
    };
    let text = toml::to_string(&record).map_err(|err| PackError::CacheIo {
        op: "encode",
        path: RECORD_FILE.to_owned(),
        source: std::io::Error::other(err),
    })?;
    let record_path = stage.join(RECORD_FILE);
    std::fs::write(&record_path, text).map_err(cache_io("write", &record_path))?;

    let old = work.path().join("old");
    if exists {
        std::fs::rename(&dest, &old).map_err(cache_io("move aside", &dest))?;
    }
    if let Err(err) = std::fs::rename(&stage, &dest) {
        if exists {
            let _ = std::fs::rename(&old, &dest);
        }
        return Err(cache_io("move into place", &dest)(err));
    }
    let _ = work.close();
    Ok(InstalledPack {
        name: pack.name,
        dir: dest,
        source: record.source,
        commit: record.commit,
        added: record.added,
    })
}

/// A temporary folder beside the installed packs, so renames stay atomic.
fn work_dir(root: &Path) -> Result<tempfile::TempDir, PackError> {
    tempfile::Builder::new()
        .prefix(".tmp-")
        .tempdir_in(root)
        .map_err(cache_io("create a folder in", root))
}

/// Shallow-clones `url` into `dest` without submodules; returns the commit.
fn clone_at(url: &str, protocol: &str, dest: &Path) -> Result<String, PackError> {
    let git_missing = |err| match err {
        PackError::GitMissing => PackError::GitRequired,
        other => other,
    };
    run_git(
        "clone",
        protocol,
        &[
            "clone".as_ref(),
            "--quiet".as_ref(),
            "--depth".as_ref(),
            "1".as_ref(),
            "--no-recurse-submodules".as_ref(),
            "--".as_ref(),
            url.as_ref(),
            dest.as_os_str(),
        ],
    )
    .map_err(git_missing)?;
    let out = run_git(
        "rev-parse",
        protocol,
        &[
            "-C".as_ref(),
            dest.as_os_str(),
            "rev-parse".as_ref(),
            "HEAD".as_ref(),
        ],
    )
    .map_err(git_missing)?;
    let commit = String::from_utf8_lossy(&out).trim().to_owned();
    if commit.len() < 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PackError::Git {
            step: "rev-parse",
            detail: "did not print a commit".to_owned(),
        });
    }
    Ok(commit)
}

/// `clone/<sub>`, refusing symlinks on the way and anything outside the clone.
fn inside_clone(clone: &Path, sub: &str) -> Result<PathBuf, PackError> {
    let mut path = clone.to_path_buf();
    for part in sub.split('/') {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(PackError::Symlink(sub.to_owned()));
            }
            Ok(_) => {}
            Err(_) => return Err(PackError::BadSubfolder("it is not in the repository")),
        }
    }
    let base = std::fs::canonicalize(clone).map_err(cache_io("read", clone))?;
    let full = std::fs::canonicalize(&path).map_err(cache_io("read", &path))?;
    if !full.starts_with(&base) || full == base.join(".git") || full.starts_with(base.join(".git"))
    {
        return Err(PackError::BadSubfolder("it is not in the repository"));
    }
    Ok(path)
}

/// Copies the regular files and folders under `src` to `dest`, skipping a
/// top-level `.git`. Refuses before copying anything when the tree holds a
/// symlink or another kind of entry, or exceeds the pack limits.
fn copy_tree(src: &Path, dest: &Path) -> Result<(), PackError> {
    let meta = std::fs::symlink_metadata(src).map_err(|source| PackError::RootIo {
        path: src.display().to_string(),
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Err(PackError::Symlink(src.display().to_string()));
    }
    if !meta.is_dir() {
        return Err(PackError::RootNotDirectory(src.display().to_string()));
    }
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut total: u64 = 0;
    let mut pending = vec![PathBuf::new()];
    while let Some(rel) = pending.pop() {
        let dir = src.join(&rel);
        for entry in std::fs::read_dir(&dir).map_err(cache_io("read", &dir))? {
            let entry = entry.map_err(cache_io("read", &dir))?;
            let name = entry.file_name();
            if rel.as_os_str().is_empty() && name == OsStr::new(".git") {
                continue;
            }
            let child = rel.join(&name);
            let shown = || child.display().to_string();
            let meta =
                std::fs::symlink_metadata(entry.path()).map_err(cache_io("read", &entry.path()))?;
            let kind = meta.file_type();
            if kind.is_symlink() {
                return Err(PackError::Symlink(shown()));
            } else if kind.is_dir() {
                dirs.push(child.clone());
                pending.push(child);
            } else if kind.is_file() {
                if files.len() >= MAX_PACK_FILES {
                    return Err(PackError::TooManyFiles { path: shown() });
                }
                total = total.saturating_add(meta.len());
                if total > MAX_PACK_BYTES {
                    return Err(PackError::TotalTooLarge {
                        pack: src.display().to_string(),
                        path: shown(),
                    });
                }
                files.push((child, meta));
            } else {
                return Err(PackError::NotRegular(shown()));
            }
        }
    }
    ensure_dir(dest)?;
    dirs.sort();
    for rel in &dirs {
        ensure_dir(&dest.join(rel))?;
    }
    for (rel, walked) in files {
        copy_file(&src.join(&rel), &dest.join(&rel), &walked)?;
    }
    Ok(())
}

/// Copies one file, refusing it when it is no longer the file that was walked.
fn copy_file(from: &Path, to: &Path, walked: &std::fs::Metadata) -> Result<(), PackError> {
    use std::io::Read;
    let file = std::fs::File::open(from).map_err(cache_io("read", from))?;
    let opened = file.metadata().map_err(cache_io("read", from))?;
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::MetadataExt;
        opened.dev() == walked.dev() && opened.ino() == walked.ino()
    };
    #[cfg(not(unix))]
    let same = {
        let _ = walked;
        true
    };
    if !opened.is_file() || !same {
        return Err(PackError::Changed {
            path: from.display().to_string(),
        });
    }
    let mut out = std::fs::File::create(to).map_err(cache_io("write", to))?;
    std::io::copy(&mut file.take(MAX_PACK_BYTES + 1), &mut out).map_err(cache_io("write", to))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Catches the password check refusing a bare user name.
    #[test]
    fn bare_user_is_accepted_and_password_refused() {
        for url in [
            "ssh://git@example.invalid/x",
            "ssh://git@example.invalid:22/x",
            "git@example.invalid:x",
            "ssh://example.invalid/x",
        ] {
            assert!(matches!(parse_source(url), Ok(Source::Git { .. })), "{url}");
        }
        for url in [
            "ssh://u:p@example.invalid/x",
            "ssh://u:@example.invalid/x",
            "git@u:p@example.invalid:x",
            "https://git@example.invalid/x",
        ] {
            assert!(
                matches!(parse_source(url), Err(PackError::BadPackSource(_))),
                "{url}"
            );
        }
    }
}
