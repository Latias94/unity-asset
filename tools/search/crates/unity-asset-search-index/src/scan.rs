use crate::{IndexPaths, IndexProgressState, SearchIndexOptions};
use anyhow::Result;
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    pub(crate) size: u64,
    pub(crate) mtime_ns: u64,
    #[serde(default)]
    pub(crate) meta_size: u64,
    #[serde(default)]
    pub(crate) meta_mtime_ns: u64,
}
#[derive(Debug, Clone)]
pub(crate) struct ScannedFile {
    pub(crate) rel_path: String,
    pub(crate) abs_path: PathBuf,
    pub(crate) fingerprint: Fingerprint,
    pub(crate) name: String,
    pub(crate) kind: String,
}
pub(crate) fn supported_ignore_files() -> Vec<String> {
    vec![
        ".gitignore".to_string(),
        ".ignore".to_string(),
        ".unity-asset-search-ignore".to_string(),
    ]
}

pub(crate) fn detect_project_ignore_files(
    project_root: &Path,
    supported: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    for name in supported {
        if project_root.join(name).is_file() {
            out.push(name.clone());
        }
    }
    out
}

pub(crate) fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if !path.is_absolute() {
        return path.to_path_buf();
    }
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }

    let mut cur = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(canon) = cur.canonicalize() {
            let mut out = canon;
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return out;
        }

        let Some(name) = cur.file_name().map(|s| s.to_os_string()) else {
            break;
        };
        if !cur.pop() {
            break;
        }
        tail.push(name);
    }
    path.to_path_buf()
}

fn configure_walk_builder_ignore(builder: &mut WalkBuilder, options: SearchIndexOptions) {
    builder
        .follow_links(false)
        .parents(false)
        .ignore(options.respect_ignore_files)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false);

    if options.respect_ignore_files {
        if options.respect_project_gitignore {
            builder.add_custom_ignore_filename(".gitignore");
        }
        builder.add_custom_ignore_filename(".unity-asset-search-ignore");
    }
}

fn is_excluded_dir(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        matches!(
            n,
            ".git"
                | "target"
                | "Library"
                | ".venv-unitypy"
                | ".unity-asset-search"
                | "unity-asset-search"
                | "Temp"
                | "Obj"
                | "Logs"
        )
    })
}

fn should_skip_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with('.'))
}

fn classify_kind(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "prefab" => "Prefab",
        "unity" => "Scene",
        "mat" => "Material",
        "cs" => "Script",
        "anim" => "AnimationClip",
        "controller" => "AnimatorController",
        "asset" => "Asset",
        "shader" => "Shader",
        "png" | "jpg" | "jpeg" | "tga" | "psd" => "Texture",
        "wav" | "mp3" | "ogg" => "Audio",
        _ => "File",
    }
    .to_string()
}

fn meta_path_for_asset(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".meta");
    PathBuf::from(name)
}

fn fingerprint_for_path(path: &Path) -> Result<Fingerprint> {
    fn parts(meta: fs::Metadata) -> (u64, u64) {
        let mtime_ns = meta
            .modified()
            .unwrap_or(std::time::UNIX_EPOCH)
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .try_into()
            .unwrap_or(u64::MAX);
        (meta.len(), mtime_ns)
    }
    let (size, mtime_ns) = parts(fs::metadata(path)?);
    let (meta_size, meta_mtime_ns) = match fs::metadata(meta_path_for_asset(path)) {
        Ok(meta) => parts(meta),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (0, 0),
        Err(e) => return Err(e.into()),
    };
    Ok(Fingerprint {
        size,
        mtime_ns,
        meta_size,
        meta_mtime_ns,
    })
}

pub(crate) fn guid(path: &Path) -> Option<String> {
    let text = fs::read_to_string(meta_path_for_asset(path)).ok()?;
    text.trim_start_matches('\u{feff}')
        .lines()
        .find_map(|line| {
            let value = line.strip_prefix("guid:")?.split('#').next()?.trim();
            unity_asset_core::Guid::from_hex(value)
                .ok()
                .map(|id| id.to_hex())
        })
}

/// Empty relative paths are valid subtree roots (including --scan-all).
pub(crate) fn normalize_watch_paths_for_incremental(
    paths: &IndexPaths,
    changed: &[PathBuf],
) -> BTreeSet<PathBuf> {
    changed
        .iter()
        .filter_map(|p| {
            let mut path = canonicalize_best_effort(&paths.project_root.join(p));
            if path.extension().is_some_and(|e| e == "meta") {
                path.set_extension("");
            }
            if path.starts_with(&paths.index_root_dir) {
                return None;
            }
            Some(path.strip_prefix(&paths.project_root).ok()?.to_owned())
        })
        .collect()
}

pub(crate) fn in_scope(path: &Path, scope: &BTreeSet<PathBuf>) -> bool {
    path.ancestors().any(|p| scope.contains(p))
}

pub(crate) fn file_at(paths: &IndexPaths, rel: &str) -> Result<ScannedFile> {
    let path = paths.project_root.join(rel);
    Ok(ScannedFile {
        rel_path: rel.to_owned(),
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        kind: classify_kind(&path),
        fingerprint: fingerprint_for_path(&path)?,
        abs_path: path,
    })
}

pub(crate) fn discover(
    paths: &IndexPaths,
    options: SearchIndexOptions,
    scope: &BTreeSet<PathBuf>,
    progress: &IndexProgressState,
) -> Result<BTreeMap<String, ScannedFile>> {
    let mut builder = WalkBuilder::new(&paths.project_root);
    configure_walk_builder_ignore(&mut builder, options);
    let ancestors: BTreeSet<_> = scope
        .iter()
        .flat_map(|p| p.ancestors().map(Path::to_owned))
        .collect();
    let roots = paths.scan_roots.clone();
    let project = paths.project_root.clone();
    let index = paths.index_root_dir.clone();
    let scope = scope.clone();
    // Start at the project so nested scans inherit the same ignore rules.
    builder.filter_entry(move |e| {
        let path = e.path();
        if path == project {
            return true;
        }
        if path.starts_with(&index) || is_excluded_dir(path) {
            return false;
        }
        let Ok(rel) = path.strip_prefix(&project) else {
            return false;
        };
        (ancestors.contains(rel) || in_scope(rel, &scope))
            && roots
                .iter()
                .any(|r| path.starts_with(r) || r.starts_with(path))
    });
    let mut files = BTreeMap::new();
    for entry in builder.build() {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type().is_some_and(|t| t.is_file())
            || should_skip_file(path)
            || path.extension().is_some_and(|e| e == "meta")
        {
            continue;
        }
        let rel = path
            .strip_prefix(&paths.project_root)?
            .to_string_lossy()
            .replace('\\', "/");
        let file = file_at(paths, &rel)?;
        files.insert(rel, file);
        progress.inc_processed(1);
    }
    Ok(files)
}
