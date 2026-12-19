use super::SerializedFileHeader;
use crate::{
    DataView,
    typetree::{RefTypes, TreeBlob, TypeTree},
};
use std::{collections::HashMap, ops::Range, sync::Arc};
use unity_asset_core::{ClassId, Guid, PathId, ScriptId};
#[derive(Debug)]
pub struct SerializedType {
    pub raw_type_id: i32,
    pub class_id: ClassId,
    pub script_type_index: i16,
    pub script_id: Option<ScriptId>,
    pub is_stripped_type: bool,
    pub old_type_hash: [u8; 16],
    pub blob: TreeBlob,
    pub type_tree: Option<Arc<TypeTree>>,
    pub type_dependencies: Vec<i32>,
    pub class_name: String,
    pub namespace: String,
    pub assembly_name: String,
}
#[derive(Debug)]
pub struct ObjectInfo {
    pub path_id: PathId,
    pub class_id: ClassId,
    pub raw_type_id: i32,
    pub type_index: Option<usize>,
    pub is_destroyed: u16,
    pub stripped: u8,
    pub script_type_index: i16,
    pub bytes: Range<usize>,
    #[cfg(feature = "write")]
    pub(super) entry: Range<usize>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileIdentifier {
    pub temp_empty: String,
    pub guid: Guid,
    pub type_: i32,
    pub path: String,
}
#[derive(Debug)]
pub struct SerializedFile {
    pub(super) header: SerializedFileHeader,
    pub(super) enable_type_tree: bool,
    pub(super) big_id_enabled: bool,
    pub(super) data: DataView,
    pub(super) objects: Vec<ObjectInfo>,
    pub(super) types: Vec<SerializedType>,
    pub(super) index: HashMap<PathId, usize>,
    pub(super) refs: RefTypes,
    pub(super) externals: Vec<FileIdentifier>,
    pub(super) ref_types: Vec<SerializedType>,
    pub(super) shared: HashMap<[u8; 16], TreeBlob>,
    pub(super) unity_version: String,
    pub(super) target_platform: i32,
    pub(super) user_information: String,
    pub(super) script_types: Vec<(i32, PathId)>,
    #[cfg(feature = "write")]
    pub(super) external_range: Range<usize>,
}
impl SerializedFile {
    pub fn enable_type_tree(&self) -> bool {
        self.enable_type_tree
    }
    pub fn big_id_enabled(&self) -> bool {
        self.big_id_enabled
    }
    pub fn header(&self) -> &SerializedFileHeader {
        &self.header
    }
    pub fn objects(&self) -> &[ObjectInfo] {
        &self.objects
    }
    pub fn types(&self) -> &[SerializedType] {
        &self.types
    }
    pub fn externals(&self) -> &[FileIdentifier] {
        &self.externals
    }
    pub fn ref_types(&self) -> &[SerializedType] {
        &self.ref_types
    }
    pub fn ref_lookup(&self) -> &RefTypes {
        &self.refs
    }
    pub fn shared_subtrees(&self) -> &HashMap<[u8; 16], TreeBlob> {
        &self.shared
    }
    pub fn unity_version(&self) -> &str {
        &self.unity_version
    }
    pub fn target_platform(&self) -> i32 {
        self.target_platform
    }
    pub fn user_information(&self) -> &str {
        &self.user_information
    }
    pub fn script_types(&self) -> &[(i32, PathId)] {
        &self.script_types
    }
}
