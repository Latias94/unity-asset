use crate::{Error, Result};
use std::{
    ops::{Deref, Range},
    path::Path,
    sync::Arc,
};
#[derive(Clone, Debug)]
pub enum SharedBytes {
    Owned(Arc<[u8]>),
    #[cfg(feature = "mmap")]
    Mapped(Arc<memmap2::Mmap>),
}
impl SharedBytes {
    pub fn from_vec(data: Vec<u8>) -> Self {
        Self::Owned(data.into())
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::from_vec(std::fs::read(path)?))
    }
    /// # Safety
    /// The file must not be modified or truncated until all clones and views are dropped.
    #[cfg(feature = "mmap")]
    pub unsafe fn open_mmap(path: impl AsRef<Path>) -> Result<Self> {
        let f = std::fs::File::open(path)?;
        Ok(Self::Mapped(Arc::new(unsafe { memmap2::Mmap::map(&f)? })))
    }
}
impl Deref for SharedBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Owned(a) => a,
            #[cfg(feature = "mmap")]
            Self::Mapped(m) => m,
        }
    }
}
#[derive(Clone, Debug)]
pub struct DataView {
    data: SharedBytes,
    range: Range<usize>,
}
impl From<Vec<u8>> for DataView {
    fn from(v: Vec<u8>) -> Self {
        Self::from_shared(SharedBytes::from_vec(v))
    }
}
impl DataView {
    pub fn from_shared(data: SharedBytes) -> Self {
        Self {
            range: 0..data.len(),
            data,
        }
    }
    pub fn from_shared_range(data: SharedBytes, range: Range<usize>) -> Result<Self> {
        Self::from_shared(data).subview(range)
    }
    pub fn subview(&self, r: Range<usize>) -> Result<Self> {
        if r.start > r.end || r.end > self.len() {
            return Err(Error::out_of_bounds(
                r.start as u64,
                r.len() as u64,
                self.len().saturating_sub(r.start) as u64,
            ));
        }
        Ok(Self {
            data: self.data.clone(),
            range: self.range.start + r.start..self.range.start + r.end,
        })
    }
    pub fn as_bytes(&self) -> &[u8] {
        self
    }
}
impl Deref for DataView {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.data[self.range.clone()]
    }
}
