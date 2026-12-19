//! Synchronous project indexing, object resolution and transactional editing.
pub use unity_asset_binary as binary;
pub use unity_asset_core as core;
pub use unity_asset_core::*;
#[cfg(feature = "decode")]
pub use unity_asset_decode as decode;
pub use unity_asset_yaml as yaml;
pub use unity_asset_yaml::YamlDocument;
#[cfg(feature = "write")]
pub mod edit;
#[cfg(feature = "write")]
pub mod editors;
pub mod environment;
#[cfg(feature = "decode")]
pub mod export_renderer;
#[cfg(feature = "decode")]
pub use export_renderer::{MeshRendererExport, export_material_mtl, export_mesh_renderer};
pub mod graph;
pub mod ids;
pub mod project;
#[cfg(feature = "write")]
pub mod save;
pub mod store;
pub mod typed;
#[cfg(feature = "generated-classes")]
#[rustfmt::skip]
pub mod generated;
pub mod view;
use UnityAssetError as Error;
#[cfg(feature = "write")]
pub use edit::{ChangeSet, EditSession};
pub use environment::Environment;
pub use graph::{
    ObjectGraph, Reference, ReferenceCounts, ReferenceGraph, ReferenceIssue, ReferenceReport,
    Resolution, TraversalLimit, TraversalLimits, TraversalResult,
};
pub use ids::*;
pub use project::{AssetPath, AssetRecord, FileKind, ProjectIndex};
#[cfg(feature = "write")]
pub use save::{SaveFailure, SavePhase, SavePlan, SaveTarget, atomic_write};
pub use store::{DocumentStore, Source, SourceStore};
pub use view::{ContainerMatch, ObjectView, OverlayView, SnapshotView};
