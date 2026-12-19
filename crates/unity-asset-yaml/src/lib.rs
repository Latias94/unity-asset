//! Synchronous Unity YAML scanning, lossless loading and selective editing.
//!
//! [YamlScanner::iter] yields one metadata record per object without building a tree.
//! [YamlDocument] retains both the original syntax and an editable core projection.
//! Untagged files with multiple keys expose the entire root mapping as properties
//! at [PathId::NULL]. For duplicate keys the last occurrence wins in the projection,
//! while the original tree retains every occurrence and [YamlDocument::warnings]
//! reports their locations. Spans always refer to the input, even after edits.
//!
//! Scalar and flow edits splice the original source. Structural edits may regenerate
//! the affected body, which can discard comments and shadowed keys in that body.
//!
//! ```rust
//! use unity_asset_yaml::{PathId, YamlDocument};
//! let source = "--- !u!1 &-7\nGameObject:\n  m_Name: Old # keep\n";
//! let mut doc = YamlDocument::parse(source)?;
//! doc.set_field(PathId(-7), "m_Name", "New")?;
//! assert_eq!(doc.to_yaml_string(), source.replace("Old", "New"));
//! # Ok::<(), unity_asset_yaml::UnityAssetError>(())
//! ```

#![forbid(unsafe_code)]

pub mod document;
pub mod emit;
pub mod header;
pub mod limits;
pub mod parse;
pub mod patch;
pub mod scan;

pub use document::{YamlDocument, YamlEntry};
pub use granit_parser::{ScalarStyle, StructureStyle};
pub use header::{DocumentHeader, FileHeader, anchor_diagnostics, validate_anchors};
pub use limits::YamlLimits;
pub use parse::{NodeKind, YamlNode, YamlWarning};
pub use patch::PatchWriter;
pub use scan::{ScannedEntry, ScannedRef, YamlScanner};
pub use unity_asset_core::{
    ClassId, Guid, LineEnding, PathId, Result, UnityAssetError, UnityClass, UnityValue, YamlRef,
};
