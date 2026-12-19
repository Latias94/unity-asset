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
    pub size: u64,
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
        let info = Self {
            offset: number("offset", "m_Offset")?,
            size: number("size", "m_Size")?,
            path: v
                .get("path")
                .or_else(|| v.get("m_Source"))
                .and_then(UnityValue::as_str)
                .unwrap_or_default()
                .into(),
        };
        info.validate()?;
        Ok(info)
    }
    pub fn select(primary: Option<&UnityValue>, fallback: Option<&UnityValue>) -> Result<Self> {
        let primary = Self::parse(primary)?;
        if !primary.is_empty_declaration() {
            return Ok(primary);
        }
        let fallback = Self::parse(fallback)?;
        if !fallback.is_empty_declaration() {
            return Ok(fallback);
        }
        Ok(Self::default())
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
        self.validate()?;
        let data = resolver
            .ok_or_else(|| Error::not_found(format!("missing resolver for {}", self.path)))?
            .resolve(self)?;
        if data.len() as u64 != self.size {
            return Err(Error::invalid_data("incorrect resource length"));
        }
        Ok(Cow::Owned(data))
    }
    fn is_empty_declaration(&self) -> bool {
        self.offset == 0 && self.size == 0 && self.path.is_empty()
    }
    fn validate(&self) -> Result<()> {
        if !self.path.is_empty() {
            if self.size == 0 {
                return Err(Error::format(
                    "streaming resource path requires a non-zero size",
                ));
            }
            self.offset
                .checked_add(self.size)
                .ok_or_else(|| Error::format("streaming resource offset and size overflow"))?;
        }
        Ok(())
    }
    fn check(&self, len: u64) -> Result<()> {
        if self.offset > len || self.size > len - self.offset {
            return Err(Error::out_of_bounds(self.offset, self.size, len));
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
        let i = self
            .bundle
            .find_resource_node(&info.path)?
            .ok_or_else(|| Error::not_found(&info.path))?;
        info.validate()?;
        self.bundle.node_range(i, info.offset, info.size)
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
        info.validate()?;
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
        let size = usize::try_from(info.size)
            .map_err(|_| Error::invalid_data("resource size exceeds address space"))?;
        let mut data = Vec::new();
        data.try_reserve_exact(size)
            .map_err(|_| Error::invalid_data("cannot allocate resource buffer"))?;
        data.resize(size, 0);
        f.read_exact(&mut data)?;
        Ok(data)
    }
}
