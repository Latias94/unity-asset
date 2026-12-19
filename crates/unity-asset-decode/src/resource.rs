//! Unity StreamingInfo and AudioClip resource references.
use std::{
    borrow::Cow,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use unity_asset_binary::AssetBundle;
use unity_asset_core::{Result, UnityAssetError as Error, UnityValue};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamingInfo {
    pub offset: u64,
    pub size: u32,
    pub path: String,
}
impl StreamingInfo {
    pub fn parse(value: Option<&UnityValue>) -> Result<Self> {
        let Some(v) = value else {
            return Ok(Self::default());
        };
        let number = |key, alias| match v.get(key).or_else(|| v.get(alias)) {
            None => Ok(0),
            Some(n) => n
                .as_u64()
                .ok_or_else(|| Error::invalid_data(format!("invalid {key}"))),
        };
        Ok(Self {
            offset: number("offset", "m_Offset")?,
            size: number("size", "m_Size")?
                .try_into()
                .map_err(|_| Error::invalid_data("resource size exceeds u32"))?,
            path: v
                .get("path")
                .or_else(|| v.get("m_Source"))
                .and_then(UnityValue::as_str)
                .unwrap_or_default()
                .into(),
        })
    }
    pub fn is_streamed(&self) -> bool {
        self.size != 0 && !self.path.is_empty()
    }
    pub fn data<'a>(
        &self,
        inline: &'a [u8],
        resolver: Option<&dyn ResourceResolver>,
    ) -> Result<Cow<'a, [u8]>> {
        if !self.is_streamed() {
            return Ok(Cow::Borrowed(inline));
        }
        let data = resolver
            .ok_or_else(|| Error::not_found(format!("missing resolver for {}", self.path)))?
            .resolve(self)?;
        if data.len() != self.size as usize {
            return Err(Error::invalid_data("incorrect resource length"));
        }
        Ok(Cow::Owned(data))
    }
    fn check(&self, len: u64) -> Result<()> {
        if self.offset > len || self.size as u64 > len - self.offset {
            return Err(Error::out_of_bounds(self.offset, self.size as u64, len));
        }
        Ok(())
    }
}

pub trait ResourceResolver {
    /// Read exactly the requested byte range.
    fn resolve(&self, info: &StreamingInfo) -> Result<Vec<u8>>;
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

pub struct BundleResourceResolver<'a> {
    bundle: &'a AssetBundle,
}
impl<'a> BundleResourceResolver<'a> {
    pub fn new(bundle: &'a AssetBundle) -> Self {
        Self { bundle }
    }
}
impl ResourceResolver for BundleResourceResolver<'_> {
    fn resolve(&self, info: &StreamingInfo) -> Result<Vec<u8>> {
        let path = info.path.strip_prefix("archive:/").unwrap_or(&info.path);
        let nodes = self.bundle.nodes();
        let i = if let Some(i) = nodes.iter().position(|n| n.name == path) {
            i
        } else {
            let mut matches = nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| basename(&n.name).eq_ignore_ascii_case(basename(path)));
            let (i, _) = matches.next().ok_or_else(|| Error::not_found(&info.path))?;
            if matches.next().is_some() {
                return Err(Error::conflict("ambiguous bundle resource"));
            }
            i
        };
        info.check(nodes[i].size as u64)?;
        let bytes = self.bundle.node_bytes(i)?;
        let start = info.offset as usize;
        Ok(bytes[start..start + info.size as usize].to_vec())
    }
}

pub struct DirResourceResolver {
    root: PathBuf,
}
impl DirResourceResolver {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().into(),
        }
    }
}
impl ResourceResolver for DirResourceResolver {
    fn resolve(&self, info: &StreamingInfo) -> Result<Vec<u8>> {
        let root = self.root.canonicalize()?;
        let path = if info.path.starts_with("archive:/") {
            basename(&info.path).to_owned()
        } else {
            info.path.replace('\\', "/")
        };
        if !Path::new(&path).components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) || path.contains(':')
        {
            return Err(Error::invalid_data("invalid relative resource path"));
        }
        let file = root.join(path).canonicalize()?;
        if !file.starts_with(&root) {
            return Err(Error::invalid_data("resource outside directory"));
        }
        let mut f = File::open(file)?;
        info.check(f.metadata()?.len())?;
        f.seek(SeekFrom::Start(info.offset))?;
        let mut data = vec![0; info.size as usize];
        f.read_exact(&mut data)?;
        Ok(data)
    }
}
