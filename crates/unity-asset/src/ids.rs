use crate::{Error, PathId, Result};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceId(pub u32);
/// Indices refer to the original directory (including non-serialized nodes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ObjectId {
    Binary {
        source: SourceId,
        file_index: usize,
        path_id: PathId,
    },
    Yaml {
        source: SourceId,
        anchor: PathId,
    },
}
impl ObjectId {
    pub fn source(self) -> SourceId {
        match self {
            Self::Binary { source, .. } | Self::Yaml { source, .. } => source,
        }
    }
    pub fn path_id(self) -> PathId {
        match self {
            Self::Binary { path_id, .. } => path_id,
            Self::Yaml { anchor, .. } => anchor,
        }
    }
    pub(crate) fn file(self) -> Result<(SourceId, usize)> {
        match self {
            Self::Binary {
                source, file_index, ..
            } => Ok((source, file_index)),
            _ => Err(Error::invalid_data("expected binary object")),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BinarySource {
    Path(PathBuf),
    WebEntry {
        web_path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archive_entry: Option<String>,
        entry_name: String,
    },
    ArchiveEntry {
        archive_path: PathBuf,
        entry_name: String,
    },
}
impl BinarySource {
    pub fn path(&self) -> &Path {
        match self {
            Self::Path(p)
            | Self::WebEntry { web_path: p, .. }
            | Self::ArchiveEntry {
                archive_path: p, ..
            } => p,
        }
    }
    pub fn entry(&self) -> Option<&str> {
        match self {
            Self::Path(_) => None,
            Self::WebEntry { entry_name, .. } | Self::ArchiveEntry { entry_name, .. } => {
                Some(entry_name)
            }
        }
    }
    pub(crate) fn web_parent(&self) -> Option<Self> {
        let Self::WebEntry {
            web_path,
            archive_entry,
            ..
        } = self
        else {
            return None;
        };
        Some(match archive_entry {
            Some(entry_name) => Self::ArchiveEntry {
                archive_path: web_path.clone(),
                entry_name: entry_name.clone(),
            },
            None => Self::Path(web_path.clone()),
        })
    }
    pub(crate) fn name(&self) -> &str {
        self.entry()
            .or_else(|| self.path().file_name()?.to_str())
            .unwrap_or_default()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ObjectLocator {
    Serialized {
        source: BinarySource,
        path_id: PathId,
    },
    Bundle {
        source: BinarySource,
        file_index: usize,
        path_id: PathId,
    },
    Yaml {
        source: BinarySource,
        anchor: PathId,
    },
}
// Preserve non-Unicode paths using native code units instead of replacement characters.
#[cfg(windows)]
fn native(path: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .map(|x| format!("{x:04x}"))
        .collect()
}
#[cfg(unix)]
fn native(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str()
        .as_bytes()
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}
fn from_native(s: &str) -> Option<PathBuf> {
    if !s.is_ascii() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let bytes = (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
            .collect::<Option<Vec<_>>>()?;
        Some(std::ffi::OsString::from_vec(bytes).into())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let units = (0..s.len())
            .step_by(4)
            .map(|i| u16::from_str_radix(s.get(i..i + 4)?, 16).ok())
            .collect::<Option<Vec<_>>>()?;
        Some(std::ffi::OsString::from_wide(&units).into())
    }
}
impl fmt::Display for ObjectLocator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (src, kind, idx, id) = match self {
            Self::Serialized { source, path_id } => (source, "serialized", "-".into(), path_id),
            Self::Bundle {
                source,
                file_index,
                path_id,
            } => (source, "bundle", file_index.to_string(), path_id),
            Self::Yaml { source, anchor } => (source, "yaml", "-".into(), anchor),
        };
        let (version, path) = match src.path().to_str() {
            Some(s) => ("bok3", s.to_owned()),
            None => ("bok4", native(src.path())),
        };
        if let BinarySource::WebEntry {
            archive_entry: Some(parent),
            entry_name,
            ..
        } = src
        {
            let entry = format!("{}|{parent}{entry_name}", parent.len());
            return write!(
                f,
                "{version}|{kind}|{idx}|{id}|{}|{path}|aw|{}|{entry}",
                path.len(),
                entry.len()
            );
        }
        let tag = match src {
            BinarySource::Path(_) => "p",
            BinarySource::WebEntry { .. } => "w",
            BinarySource::ArchiveEntry { .. } => "a",
        };
        let entry = src.entry().unwrap_or_default();
        if version == "bok3" && tag == "p" {
            return write!(f, "bok2|{kind}|{idx}|{id}|{}|{path}|0|", path.len());
        }
        write!(
            f,
            "{version}|{kind}|{idx}|{id}|{}|{path}|{tag}|{}|{entry}",
            path.len(),
            entry.len()
        )
    }
}
fn parse(s: &str) -> Option<ObjectLocator> {
    let mut parts = s.splitn(6, '|');
    let version = parts.next()?;
    let kind = parts.next()?;
    let idx = parts.next()?;
    let path_id = PathId(parts.next()?.parse().ok()?);
    let length = parts.next()?.parse().ok()?;
    let (path, rest) = parts.next()?.split_at_checked(length)?;
    let path = if version == "bok4" {
        from_native(path)?
    } else {
        PathBuf::from(path)
    };
    let source = if version == "bok1" && rest.is_empty() {
        BinarySource::Path(path)
    } else {
        let rest = rest.strip_prefix('|')?;
        let (tag, rest) = match version {
            "bok2" => ("legacy", rest),
            "bok3" | "bok4" => rest.split_once('|')?,
            _ => return None,
        };
        let (len, name) = rest.split_once('|')?;
        if name.len() != len.parse::<usize>().ok()? {
            return None;
        }
        let entry_name = name.to_owned();
        match tag {
            "legacy" | "p" if name.is_empty() => BinarySource::Path(path),
            "legacy" | "w" => BinarySource::WebEntry {
                web_path: path,
                archive_entry: None,
                entry_name,
            },
            "aw" => {
                let (length, rest) = name.split_once('|')?;
                let (outer, inner) = rest.split_at_checked(length.parse().ok()?)?;
                BinarySource::WebEntry {
                    web_path: path,
                    archive_entry: Some(outer.into()),
                    entry_name: inner.into(),
                }
            }
            "a" => BinarySource::ArchiveEntry {
                archive_path: path,
                entry_name,
            },
            _ => return None,
        }
    };
    match (kind, idx) {
        ("bundle", _) => Some(ObjectLocator::Bundle {
            source,
            file_index: idx.parse().ok()?,
            path_id,
        }),
        ("serialized", "-" | "") => Some(ObjectLocator::Serialized { source, path_id }),
        ("yaml", "-" | "") => Some(ObjectLocator::Yaml {
            source,
            anchor: path_id,
        }),
        _ => None,
    }
}
impl FromStr for ObjectLocator {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        parse(s).ok_or_else(|| Error::format("invalid object locator"))
    }
}
