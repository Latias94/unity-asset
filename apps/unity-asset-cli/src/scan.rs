use crate::cli::Kind;
use anyhow::{Context, Result, ensure};
use ignore::WalkBuilder;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
use unity_asset_binary::{UnityFileKind, sniff_unity_file_kind_with_len};

pub fn pool(jobs: usize) -> Result<rayon::ThreadPool> {
    let threads = if jobs == 0 {
        std::thread::available_parallelism().map_or(1, usize::from)
    } else {
        jobs
    };
    Ok(rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?)
}

pub fn prefix(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(path)?.take(128).read_to_end(&mut bytes)?;
    Ok(bytes)
}
impl Kind {
    pub fn accepts(self, k: UnityFileKind) -> bool {
        matches!(
            (self, k),
            (Self::Auto, _)
                | (Self::Bundle, UnityFileKind::AssetBundle)
                | (Self::Serialized, UnityFileKind::SerializedFile)
                | (Self::Web, UnityFileKind::WebFile)
        )
    }
}
pub fn binary(input: &Path, kind: Kind) -> Result<Vec<PathBuf>> {
    let files = binary_candidates(input, kind)?;
    ensure!(
        !files.is_empty(),
        "no matching files in {}",
        input.display()
    );
    Ok(files)
}
pub fn binary_candidates(input: &Path, kind: Kind) -> Result<Vec<PathBuf>> {
    discover(input, |path| {
        if matches!(extension(path).as_str(), "ress" | "resource") {
            return Ok(false);
        }
        let k = sniff_unity_file_kind_with_len(&prefix(path)?, path.metadata()?.len());
        Ok(k.is_some_and(|k| kind.accepts(k))
            || (k.is_none()
                && matches!(extension(path).as_str(), "ab" | "bundle" | "unity3d")
                && kind.accepts(UnityFileKind::AssetBundle)))
    })
}
fn extension(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
pub fn yaml(input: &Path) -> Result<Vec<PathBuf>> {
    let files = discover(input, |path| {
        let b = prefix(path)?;
        let b = b
            .strip_prefix(&[239, 187, 191])
            .unwrap_or(&b)
            .trim_ascii_start();
        Ok(b.starts_with(b"%YAML")
            || b.starts_with(b"--- !u!")
            || b.starts_with(b"%TAG !u!")
            || matches!(
                extension(path).as_str(),
                "yaml"
                    | "yml"
                    | "meta"
                    | "prefab"
                    | "unity"
                    | "asset"
                    | "mat"
                    | "anim"
                    | "controller"
            ) && !b.contains(&0))
    })?;
    ensure!(
        !files.is_empty(),
        "no matching files in {}",
        input.display()
    );
    Ok(files)
}
fn discover(input: &Path, accept: impl Fn(&Path) -> Result<bool>) -> Result<Vec<PathBuf>> {
    if input.is_file() {
        return Ok(vec![input.to_owned()]);
    }
    ensure!(input.is_dir(), "input does not exist: {}", input.display());
    let mut files = vec![];
    for entry in WalkBuilder::new(input)
        .standard_filters(false)
        .filter_entry(|e| e.depth() == 0 || e.file_name() != ".git")
        .build()
    {
        let entry = entry?;
        let p = entry.path();
        if entry.file_type().is_some_and(|t| t.is_file())
            && accept(p).with_context(|| p.display().to_string())?
        {
            files.push(p.to_owned())
        }
    }
    files.sort();
    Ok(files)
}
