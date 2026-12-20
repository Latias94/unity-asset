use crate::{IndexPaths, IndexProgressState, SearchIndexOptions};
use anyhow::{Context, Result};
use ignore::{WalkBuilder, WalkState};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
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

fn metadata_parts(meta: &fs::Metadata) -> (u64, u64) {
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

fn meta_fingerprint_for_asset(path: &Path) -> Result<(u64, u64)> {
    match fs::metadata(meta_path_for_asset(path)) {
        Ok(meta) => Ok(metadata_parts(&meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((0, 0)),
        Err(e) => Err(e.into()),
    }
}

fn fingerprint_for_path(path: &Path) -> Result<Fingerprint> {
    let (size, mtime_ns) = metadata_parts(&fs::metadata(path)?);
    let (meta_size, meta_mtime_ns) = meta_fingerprint_for_asset(path)?;
    Ok(Fingerprint {
        size,
        mtime_ns,
        meta_size,
        meta_mtime_ns,
    })
}

fn parse_guid_from_text(text: &str) -> Option<String> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .find_map(|line| {
            let value = line.strip_prefix("guid:")?.split('#').next()?.trim();
            unity_asset_core::Guid::from_hex(value)
                .ok()
                .map(|id| id.to_hex())
        })
}

pub fn guid_for_asset_path(project_root: &Path, relative: &str) -> Result<String> {
    use std::path::Component;
    let path = Path::new(relative);
    anyhow::ensure!(
        path.file_name().is_some()
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
        "expected a project-relative asset path"
    );
    let root = project_root.canonicalize()?;
    let asset = root.join(path);
    let meta = meta_path_for_asset(&asset)
        .canonicalize()
        .context("missing asset metadata")?;
    anyhow::ensure!(
        meta.starts_with(&root)
            && meta.is_file()
            && canonicalize_best_effort(&asset).starts_with(&root),
        "asset path escapes project root"
    );
    guid(&asset).context("asset metadata has no valid GUID")
}

pub(crate) fn guid(path: &Path) -> Option<String> {
    let meta_path = meta_path_for_asset(path);
    let mut file = fs::File::open(&meta_path).ok()?;
    let mut head = [0u8; 512];
    let mut filled = 0;
    while filled < head.len() {
        let n = file.read(&mut head[filled..]).ok()?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    if let Some(id) = parse_guid_from_text(&String::from_utf8_lossy(&head[..filled])) {
        return Some(id);
    }
    if filled < head.len() {
        return None;
    }
    let mut rest = Vec::with_capacity(1024);
    rest.extend_from_slice(&head[..filled]);
    file.read_to_end(&mut rest).ok()?;
    parse_guid_from_text(&String::from_utf8_lossy(&rest))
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

pub(crate) fn worker_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8)
}

fn index_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(worker_threads())
            .thread_name(|idx| format!("unity-search-idx-{idx}"))
            .build()
            .ok()
    })
    .as_ref()
}

pub(crate) fn run_in_pool<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    match index_pool() {
        Some(pool) => pool.install(work),
        None => work(),
    }
}

pub(crate) fn discover(
    paths: &IndexPaths,
    options: SearchIndexOptions,
    scope: &BTreeSet<PathBuf>,
    progress: &IndexProgressState,
) -> Result<BTreeMap<String, ScannedFile>> {
    struct RawEntry {
        rel_path: String,
        abs_path: PathBuf,
        size: u64,
        mtime_ns: u64,
    }

    let mut builder = WalkBuilder::new(&paths.project_root);
    configure_walk_builder_ignore(&mut builder, options);
    builder.threads(worker_threads());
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
        let in_selected_scope = ancestors.contains(rel)
            || in_scope(rel, &scope)
            || (path.extension().is_some_and(|ext| ext == "meta")
                && in_scope(&rel.with_extension(""), &scope));
        in_selected_scope
            && roots
                .iter()
                .any(|r| path.starts_with(r) || r.starts_with(path))
    });

    struct LocalBatch<'a> {
        assets: Vec<RawEntry>,
        metas: Vec<(String, (u64, u64))>,
        shared_assets: &'a Mutex<Vec<RawEntry>>,
        shared_metas: &'a Mutex<HashMap<String, (u64, u64)>>,
    }
    impl LocalBatch<'_> {
        fn flush(&mut self) {
            if !self.assets.is_empty() {
                self.shared_assets
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .append(&mut self.assets);
            }
            if !self.metas.is_empty() {
                self.shared_metas
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend(self.metas.drain(..));
            }
        }
    }
    impl Drop for LocalBatch<'_> {
        fn drop(&mut self) {
            self.flush();
        }
    }

    let collected_assets = Mutex::new(Vec::<RawEntry>::new());
    let collected_metas = Mutex::new(HashMap::<String, (u64, u64)>::new());
    let first_error = Mutex::new(None::<anyhow::Error>);
    let project_root = &paths.project_root;

    builder.build_parallel().run(|| {
        let mut batch = LocalBatch {
            assets: Vec::new(),
            metas: Vec::new(),
            shared_assets: &collected_assets,
            shared_metas: &collected_metas,
        };
        let first_error = &first_error;
        Box::new(move |entry| {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    let mut slot = first_error.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_none() {
                        *slot = Some(err.into());
                    }
                    return WalkState::Quit;
                }
            };
            let path = entry.path();
            if !entry.file_type().is_some_and(|t| t.is_file()) || should_skip_file(path) {
                return WalkState::Continue;
            }
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(err) => {
                    let mut slot = first_error.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_none() {
                        *slot = Some(err.into());
                    }
                    return WalkState::Quit;
                }
            };
            let Ok(rel_path) = path.strip_prefix(project_root) else {
                return WalkState::Continue;
            };
            let rel = rel_path.to_string_lossy().replace('\\', "/");
            let (size, mtime_ns) = metadata_parts(&meta);
            if let Some(asset_rel) = rel.strip_suffix(".meta") {
                batch.metas.push((asset_rel.to_owned(), (size, mtime_ns)));
                if batch.metas.len() >= 1024 {
                    batch.flush();
                }
                return WalkState::Continue;
            }
            batch.assets.push(RawEntry {
                rel_path: rel,
                abs_path: path.to_path_buf(),
                size,
                mtime_ns,
            });
            progress.inc_processed(1);
            if batch.assets.len() >= 1024 {
                batch.flush();
            }
            WalkState::Continue
        })
    });

    if let Some(err) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(err);
    }

    let raw_assets = collected_assets
        .into_inner()
        .unwrap_or_else(|e| e.into_inner());
    let meta_map = collected_metas
        .into_inner()
        .unwrap_or_else(|e| e.into_inner());
    let build_file = |entry: RawEntry| -> Result<ScannedFile> {
        let (meta_size, meta_mtime_ns) = match meta_map.get(&entry.rel_path) {
            Some(&pair) => pair,
            None => meta_fingerprint_for_asset(&entry.abs_path)?,
        };
        let name = entry
            .abs_path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let kind = classify_kind(&entry.abs_path);
        Ok(ScannedFile {
            rel_path: entry.rel_path,
            abs_path: entry.abs_path,
            fingerprint: Fingerprint {
                size: entry.size,
                mtime_ns: entry.mtime_ns,
                meta_size,
                meta_mtime_ns,
            },
            name,
            kind,
        })
    };
    let scanned: Result<Vec<ScannedFile>> = if raw_assets.len() <= 64 {
        raw_assets.into_iter().map(build_file).collect()
    } else {
        run_in_pool(|| raw_assets.into_par_iter().map(build_file).collect())
    };
    let mut files = BTreeMap::new();
    for file in scanned? {
        files.insert(file.rel_path.clone(), file);
    }
    Ok(files)
}
