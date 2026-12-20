//! Per-user endpoint discovery using only the standard library.
use std::{
    env, fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub fn registry_dir() -> Option<PathBuf> {
    let var = |key| {
        env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = var("UNITY_SEARCH_REGISTRY_DIR") {
        return Some(dir);
    }
    let cache = if cfg!(windows) {
        var("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Caches")
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|p| p.join(".cache")))?
    };
    Some(cache.join("unity-asset-search"))
}

pub fn normalize_path(path: &Path) -> String {
    let text = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_owned())
        .to_string_lossy()
        .replace('\\', "/");
    let text = text
        .strip_prefix("//?/UNC/")
        .map(|s| format!("//{s}"))
        .unwrap_or_else(|| text.trim_start_matches("//?/").to_owned());
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}
pub fn discover_project_root(start: &Path) -> PathBuf {
    let mut fallback = None;
    for dir in start.ancestors().filter(|dir| dir.join("Assets").is_dir()) {
        if dir.join("ProjectSettings").is_dir() {
            return dir.to_owned();
        }
        fallback.get_or_insert(dir);
    }
    fallback.unwrap_or(Path::new(".")).to_owned()
}

/// Read a complete snapshot. Writers publish via a same-directory rename.
pub fn read(dir: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(dir.join("endpoints.v1.json")) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Serialize read-modify-write operations between independent daemon processes.
pub fn update(edit: impl FnOnce(Option<&[u8]>) -> io::Result<Vec<u8>>) -> io::Result<()> {
    let Some(dir) = registry_dir() else {
        return Ok(());
    };
    fs::create_dir_all(&dir)?;
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("endpoints.v1.lock"))?;
    lock.lock()?;
    let bytes = edit(read(&dir)?.as_deref())?;
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = dir.join(format!("endpoints.v1.{}.{nonce}.tmp", std::process::id()));
    let mut staged = fs::File::create_new(&temp)?;
    let result = (move || {
        staged.write_all(&bytes)?;
        staged.sync_all()
    })()
    .and_then(|_| fs::rename(&temp, dir.join("endpoints.v1.json")));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefers_full_projects_then_nearest_assets_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let nested = root.join("Assets/Inner");
        let deep = nested.join("Assets/Deep");
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(discover_project_root(&deep), nested);
        fs::create_dir(root.join("ProjectSettings")).unwrap();
        assert_eq!(discover_project_root(&deep), root);
        fs::create_dir(nested.join("ProjectSettings")).unwrap();
        assert_eq!(discover_project_root(&deep), nested);
        assert_eq!(
            discover_project_root(Path::new("nonexistent")),
            Path::new(".")
        );
    }
}
