use crate::{AssetBundle, DataView, Result, SerializedFile, SharedBytes, WebFile};
use std::path::Path;
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum UnityFileKind {
    AssetBundle,
    SerializedFile,
    WebFile,
}
#[derive(Debug)]
pub enum UnityFile {
    AssetBundle(Box<AssetBundle>),
    SerializedFile(Box<SerializedFile>),
    WebFile(Box<WebFile>),
}
const _: () = assert!(size_of::<UnityFile>() <= 64);
impl UnityFile {
    pub fn kind(&self) -> UnityFileKind {
        match self {
            Self::AssetBundle(_) => UnityFileKind::AssetBundle,
            Self::WebFile(_) => UnityFileKind::WebFile,
            Self::SerializedFile(_) => UnityFileKind::SerializedFile,
        }
    }
}
pub fn sniff_unity_file_kind_prefix(b: &[u8]) -> Option<UnityFileKind> {
    if b.starts_with(b"UnityWebData")
        || b.starts_with(b"TuanjieWebData")
        || b.starts_with(&[31, 139])
        || b.get(32..38) == Some(b"brotli")
    {
        Some(UnityFileKind::WebFile)
    } else if ["UnityFS", "UnityWeb", "UnityRaw"]
        .iter()
        .any(|s| b.starts_with(s.as_bytes()))
    {
        Some(UnityFileKind::AssetBundle)
    } else if b.len() >= 16 && (1..=26).contains(&u32::from_be_bytes(b[8..12].try_into().unwrap()))
    {
        Some(UnityFileKind::SerializedFile)
    } else {
        None
    }
}
pub fn load_unity_file(path: impl AsRef<Path>) -> Result<UnityFile> {
    load_view(DataView::from_shared(SharedBytes::open(path)?))
}
pub fn load_unity_file_from_memory(data: Vec<u8>) -> Result<UnityFile> {
    load_view(data.into())
}
pub fn load_view(data: DataView) -> Result<UnityFile> {
    match sniff_unity_file_kind_prefix(&data) {
        Some(UnityFileKind::AssetBundle) => Ok(UnityFile::AssetBundle(Box::new(
            AssetBundle::from_view(data)?,
        ))),
        Some(UnityFileKind::SerializedFile) => Ok(UnityFile::SerializedFile(Box::new(
            SerializedFile::from_view(data)?,
        ))),
        _ => Ok(UnityFile::WebFile(Box::new(WebFile::from_view(data)?))),
    }
}
/// # Safety
/// Keep the file immutable and untruncated while the returned file or any derived views exist.
#[cfg(feature = "mmap")]
pub unsafe fn load_unity_file_mmap(path: impl AsRef<Path>) -> Result<UnityFile> {
    load_view(DataView::from_shared(unsafe {
        SharedBytes::open_mmap(path)?
    }))
}
