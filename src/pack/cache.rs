//! The per-user cache for downloaded packs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::PackError;

/// Environment variable that overrides the cache root.
pub const HOME_ENV: &str = "CONTEXT_YIELD_HOME";
const APP_DIR: &str = "context-yield";

/// The cache root, created (mode 0700 on unix) when missing.
///
/// `$CONTEXT_YIELD_HOME` if set; else `$XDG_DATA_HOME/context-yield`,
/// falling back to `~/.local/share/context-yield` on Linux;
/// `~/Library/Application Support/context-yield` on macOS;
/// `%LOCALAPPDATA%\context-yield` on Windows.
pub fn cache_root() -> Result<PathBuf, PackError> {
    let root = cache_root_from(|name| std::env::var_os(name))?;
    ensure_dir(&root)?;
    Ok(root)
}

/// [`cache_root`] without creating anything, reading variables from `env`.
pub(crate) fn cache_root_from(
    env: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, PackError> {
    let var = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(home) = var(HOME_ENV) {
        return Ok(home);
    }
    platform_root(&var)
        .map(|base| base.join(APP_DIR))
        .ok_or(PackError::NoCacheRoot)
}

#[cfg(windows)]
fn platform_root(var: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    var("LOCALAPPDATA").filter(|p| p.is_absolute())
}

#[cfg(target_os = "macos")]
fn platform_root(var: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let home = var("HOME").filter(|p| p.is_absolute())?;
    Some(home.join("Library/Application Support"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_root(var: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    // The XDG spec says to ignore a relative XDG_DATA_HOME.
    if let Some(xdg) = var("XDG_DATA_HOME").filter(|p| p.is_absolute()) {
        return Some(xdg);
    }
    let home = var("HOME").filter(|p| p.is_absolute())?;
    Some(home.join(".local/share"))
}

/// Creates `path` and any missing parents, each with mode 0700 on unix.
pub(crate) fn ensure_dir(path: &Path) -> Result<(), PackError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(cache_io("create", path))
}

pub(crate) fn cache_io(op: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> PackError {
    let path = path.display().to_string();
    move |source| PackError::CacheIo { op, path, source }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn cache_root_honors_override() {
        let root = cache_root_from(env(&[
            (HOME_ENV, "/tmp/cy-home"),
            ("XDG_DATA_HOME", "/tmp/xdg"),
            ("HOME", "/home/u"),
            ("LOCALAPPDATA", "C:\\Users\\u\\AppData\\Local"),
        ]))
        .unwrap();
        assert_eq!(root, PathBuf::from("/tmp/cy-home"));
    }

    #[test]
    fn empty_override_is_ignored() {
        let root = cache_root_from(env(&[
            (HOME_ENV, ""),
            ("XDG_DATA_HOME", "/tmp/xdg"),
            ("HOME", "/home/u"),
            ("LOCALAPPDATA", "/tmp/local"),
        ]))
        .unwrap();
        assert_ne!(root, PathBuf::from(""));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_uses_xdg_then_home() {
        let xdg = cache_root_from(env(&[("XDG_DATA_HOME", "/tmp/xdg"), ("HOME", "/home/u")]));
        assert_eq!(xdg.unwrap(), PathBuf::from("/tmp/xdg/context-yield"));
        let relative = cache_root_from(env(&[("XDG_DATA_HOME", "rel"), ("HOME", "/home/u")]));
        assert_eq!(
            relative.unwrap(),
            PathBuf::from("/home/u/.local/share/context-yield")
        );
        let home = cache_root_from(env(&[("HOME", "/home/u")]));
        assert_eq!(
            home.unwrap(),
            PathBuf::from("/home/u/.local/share/context-yield")
        );
        assert!(matches!(
            cache_root_from(env(&[])),
            Err(PackError::NoCacheRoot)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn ensure_dir_uses_0700() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a/b");
        ensure_dir(&nested).unwrap();
        for p in [dir.path().join("a"), nested] {
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", p.display());
        }
    }
}
