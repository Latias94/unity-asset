use std::{path::PathBuf, sync::Arc};
use unity_asset::{binary::typetree::*, *};
pub fn sample() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/samples/banner_1")
}
/// Minimal v17 file with no embedded schema, one negative ID and a PPtr.
pub fn opaque() -> Vec<u8> {
    opaque_class(49)
}
pub fn opaque_class(class_id: i32) -> Vec<u8> {
    let mut m = b"2022.3.0f1\0".to_vec();
    m.extend(19i32.to_le_bytes());
    m.push(0);
    m.extend(1i32.to_le_bytes());
    m.extend(class_id.to_le_bytes());
    m.extend([0, 255, 255]);
    m.extend([0; 16]);
    m.extend(1i32.to_le_bytes());
    m.resize(m.len().next_multiple_of(4), 0);
    m.extend((-42i64).to_le_bytes());
    m.extend([0; 4]);
    m.extend(16i32.to_le_bytes());
    m.extend([0; 13]);
    let offset = (20 + m.len()).next_multiple_of(16);
    let mut bytes = vec![];
    for n in [m.len(), offset + 16, 17, offset] {
        bytes.extend((n as u32).to_be_bytes());
    }
    bytes.extend([0; 4]);
    bytes.extend(m);
    bytes.resize(offset, 0);
    bytes.extend(17i32.to_le_bytes());
    bytes.extend([0; 12]);
    bytes
}
pub struct Resolver(pub SchemaCoverage);
impl SchemaResolver for Resolver {
    fn resolve(&self, key: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        assert_eq!(key.class_id, ClassId(49));
        let tree = TypeTree::new(vec![
            TypeNode::new(0, "TextAsset", "Base"),
            TypeNode::new(1, "int", "value"),
            TypeNode::new(1, "PPtr<Object>", "link"),
            TypeNode::new(2, "int", "m_FileID"),
            TypeNode::new(2, "SInt64", "m_PathID"),
        ])?;
        Ok(Some(ResolvedSchema {
            tree: Arc::new(tree),
            coverage: self.0,
        }))
    }
}
