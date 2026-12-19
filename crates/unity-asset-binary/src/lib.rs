//! Synchronous Unity binary containers, schemas and transactional editing.
//!
//! Use [load_unity_file] for owned input. Bundle directory indices are stable,
//! including streamed resources. A [SerializedFile] exposes borrowed handles
//! over immutable object and type tables. Embedded and external schemas share
//! one compiled traversal for inspection and editing.
//!
//! The default write feature provides streaming writers and isolated edit
//! sessions. Memory mapping requires the mmap feature and an explicit lifetime
//! guarantee from the caller.

pub mod bundle;
pub mod compression;
pub mod file;
pub mod io;
pub mod serialized_file;
pub mod storage;
pub mod typetree;
pub mod unity_version;
pub mod webfile;
use UnityAssetError as Error;
pub use bundle::*;
pub use compression::CompressionCodec;
pub use file::*;
pub use io::*;
pub use serialized_file::*;
pub use storage::*;
#[cfg(feature = "typetree-gen")]
pub use typetree::AssemblyTypeTreeGenerator;
pub use unity_asset_core::{ErrorContext, Result, UnityAssetError};
pub use unity_version::UnityVersion;
pub use webfile::*;
fn check_limit(kind: &'static str, n: usize, max: usize) -> Result<usize> {
    if n > max {
        Err(Error::limit_exceeded(kind, n as u64, max as u64))
    } else {
        Ok(n)
    }
}
fn size(n: u64) -> Result<usize> {
    usize::try_from(n).map_err(|_| Error::invalid_data("offset exceeds address space"))
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b)
        .ok_or_else(|| Error::invalid_data("offset overflow"))
}
#[cfg(feature = "write")]
fn narrow(n: usize) -> Result<u32> {
    u32::try_from(n).map_err(|_| Error::invalid_data("size exceeds u32"))
}
