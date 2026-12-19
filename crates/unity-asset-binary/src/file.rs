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
    sniff(b, None)
}

/// As with prefix sniffing, also check the declared SerializedFile length.
pub fn sniff_unity_file_kind_with_len(prefix: &[u8], total_len: u64) -> Option<UnityFileKind> {
    sniff(prefix, Some(total_len))
}

fn serialized_length(b: &[u8]) -> Option<u64> {
    if b.len() < 16 {
        return None;
    }
    let word = |i| u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as u64;
    let version = word(8);
    if !(1..=26).contains(&version) {
        return None;
    }
    if version < 9 {
        // Legacy metadata follows the data, including the endian flag.
        return (word(0) > 0 && word(12) >= 16 && word(12) + word(0) <= word(4)).then(|| word(4));
    }
    if *b.get(16)? > 1 {
        return None;
    }
    let (header, metadata, size, offset) = if version < 22 {
        (20, word(0), word(4), word(12))
    } else {
        if b.len() < 48 {
            return None;
        }
        let wide = |i| u64::from_be_bytes(b[i..i + 8].try_into().unwrap());
        (48, word(20), wide(24), wide(32))
    };
    (metadata > 0 && header + metadata <= offset && offset <= size).then_some(size)
}

fn sniff(b: &[u8], total: Option<u64>) -> Option<UnityFileKind> {
    if matches!(
        b,
        [0x89, b'P', b'N', b'G', ..]
            | [0xff, 0xd8, 0xff, ..]
            | [b'G', b'I', b'F', b'8', ..]
            | [b'R', b'I', b'F', b'F', ..]
            | [0x7f, b'E', b'L', b'F', ..]
            | [b'P', b'K', 3, 4, ..]
    ) {
        return None;
    }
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
    } else if serialized_length(b).is_some_and(|size| total.is_none_or(|len| size == len)) {
        Some(UnityFileKind::SerializedFile)
    } else if crate::webfile::brotli_prefix(b) {
        Some(UnityFileKind::WebFile)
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
    load_view_with_options(data, Default::default())
}
pub fn load_view_with_options(data: DataView, limits: crate::BundleLimits) -> Result<UnityFile> {
    match sniff_unity_file_kind_with_len(&data, data.len() as u64) {
        Some(UnityFileKind::AssetBundle) => Ok(UnityFile::AssetBundle(Box::new(
            AssetBundle::parse(data, limits)?,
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
