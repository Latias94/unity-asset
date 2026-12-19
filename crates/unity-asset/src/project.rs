//! Metadata only. No class projections or source text survive the walk.
use crate::{
    Error, Guid, Result,
    binary::{UnityFileKind, sniff_unity_file_kind_prefix},
};
use ignore::{WalkBuilder, WalkState};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
pub type AssetPath = PathBuf;
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum FileKind {
    Yaml,
    SerializedFile,
    Bundle,
    WebFile,
    Archive,
    Resource,
    Other,
}
impl FileKind {
    pub(crate) fn sniff(path: &Path, prefix: &[u8]) -> Self {
        let b = prefix
            .strip_prefix(&[239, 187, 191])
            .unwrap_or(prefix)
            .trim_ascii_start();
        if b.starts_with(b"%YAML") || b.starts_with(b"--- !u!") || b.starts_with(b"%TAG !u!") {
            return Self::Yaml;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "ress" | "resource") {
            return Self::Resource;
        }
        if prefix.starts_with(b"PK\x03\x04") && matches!(ext.as_str(), "zip" | "apk") {
            return Self::Archive;
        }
        match sniff_unity_file_kind_prefix(prefix) {
            Some(UnityFileKind::SerializedFile) if plausible_header(prefix) => Self::SerializedFile,
            Some(UnityFileKind::SerializedFile) => Self::Other,
            Some(UnityFileKind::AssetBundle) => Self::Bundle,
            Some(UnityFileKind::WebFile) => Self::WebFile,
            None if matches!(ext.as_str(), "yaml" | "yml" | "meta") => Self::Yaml,
            None => Self::Other,
        }
    }
    pub(crate) fn loadable(self) -> bool {
        !matches!(self, Self::Resource | Self::Other)
    }
}
#[derive(Clone, Debug)]
pub struct AssetRecord {
    pub path: AssetPath,
    pub guid: Option<Guid>,
    pub kind: FileKind,
    pub size: u64,
    pub mtime: SystemTime,
}
fn header(path: &Path, n: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    File::open(path)?.take(n).read_to_end(&mut buf)?;
    Ok(buf)
}
impl AssetRecord {
    fn read(path: PathBuf) -> Result<Self> {
        let meta = fs::metadata(&path)?;
        let kind = FileKind::sniff(&path, &header(&path, 128)?);
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(".meta");
        let guid = match header(Path::new(&sidecar), 4096) {
            Ok(bytes) => String::from_utf8_lossy(&bytes)
                .trim_start_matches('\u{feff}')
                .lines()
                .find_map(|line| {
                    Guid::from_hex(line.strip_prefix("guid:")?.split_whitespace().next()?).ok()
                }),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            path,
            guid,
            kind,
            size: meta.len(),
            mtime: meta.modified()?,
        })
    }
}
#[derive(Default, Debug)]
pub struct ProjectIndex {
    root: PathBuf,
    assets: BTreeMap<AssetPath, AssetRecord>,
    guids: BTreeMap<Guid, AssetPath>,
}
impl ProjectIndex {
    pub fn scan(root: impl AsRef<Path>) -> Result<Self> {
        let root = fs::canonicalize(root)?;
        let records = Mutex::new(Vec::new());
        WalkBuilder::new(&root)
            .require_git(false)
            .follow_links(false)
            .filter_entry(|e| {
                e.depth() == 0
                    || !matches!(
                        e.file_name().to_str(),
                        Some(
                            "Library"
                                | "Temp"
                                | "Logs"
                                | ".git"
                                | ".vs"
                                | "obj"
                                | "bin"
                                | "UserSettings"
                        )
                    )
            })
            .build_parallel()
            .run(|| {
                Box::new(|item| {
                    let result = match item {
                        Ok(e)
                            if e.file_type().is_some_and(|t| t.is_file()) && !is_meta(e.path()) =>
                        {
                            AssetRecord::read(e.into_path())
                        }
                        Ok(_) => return WalkState::Continue,
                        Err(e) => Err(Error::format(e.to_string())),
                    };
                    records.lock().unwrap().push(result);
                    WalkState::Continue
                })
            });
        let mut index = Self {
            root,
            ..Default::default()
        };
        let mut entries = records
            .into_inner()
            .unwrap()
            .into_iter()
            .collect::<Result<Vec<_>>>()?;
        use rayon::slice::ParallelSliceMut;
        entries.par_sort_by(|a, b| a.path.cmp(&b.path));
        for asset in entries {
            index.insert(asset)?
        }
        Ok(index)
    }
    fn insert(&mut self, asset: AssetRecord) -> Result<()> {
        if let Some(g) = asset.guid {
            if self.guids.get(&g).is_some_and(|old| old != &asset.path) {
                return Err(Error::conflict(format!("duplicate GUID {}", g.to_hex())));
            }
        }
        self.remove(&asset.path);
        if let Some(g) = asset.guid {
            self.guids.insert(g, asset.path.clone());
        }
        self.assets.insert(asset.path.clone(), asset);
        Ok(())
    }
    fn remove(&mut self, p: &Path) {
        if let Some(g) = self.assets.remove(p).and_then(|a| a.guid) {
            self.guids.remove(&g);
        }
    }
    pub fn update_path(&mut self, path: impl AsRef<Path>) -> Result<()> {
        let mut path = self.root.join(path);
        if is_meta(&path) {
            path.set_extension("");
        }
        if path.is_file() {
            self.insert(AssetRecord::read(path)?)
        } else {
            self.remove(&path);
            Ok(())
        }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn assets(&self) -> impl ExactSizeIterator<Item = &AssetRecord> {
        self.assets.values()
    }
    pub fn by_guid(&self, g: Guid) -> Option<&AssetRecord> {
        self.assets.get(self.guids.get(&g)?)
    }
    pub fn get(&self, path: impl AsRef<Path>) -> Option<&AssetRecord> {
        self.assets.get(&self.root.join(path))
    }
}
fn is_meta(p: &Path) -> bool {
    p.extension().is_some_and(|s| s == "meta")
}

// The binary prefix detector checks the version word alone. PNG's IHDR
// length is 13 at that same position. Reject impossible header ranges before
// reading the rest of an unrelated project file or compressed archive entry.
fn plausible_header(bytes: &[u8]) -> bool {
    let word = |at| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as u64;
    let version = word(8);
    if version < 9 {
        return word(0) > 0 && word(12) >= 16 && word(12) + word(0) <= word(4);
    }
    if bytes.get(16).is_none_or(|flag| *flag > 1) {
        return false;
    }
    if version < 22 {
        return 20 + word(0) <= word(12) && word(12) <= word(4);
    }
    if bytes.len() < 48 {
        return false;
    }
    let wide = |at| u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap());
    48 + word(20) <= wide(32) && wide(32) <= wide(24)
}
