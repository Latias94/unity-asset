use crate::{Error, Result, check_limit};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct TypeNode {
    pub type_name: String,
    pub name: String,
    pub level: u8,
    pub byte_size: i32,
    pub version: i32,
    pub index: i32,
    pub type_flags: u32,
    pub meta_flags: u32,
    pub ref_type_hash: u64,
    pub variable_count: i32,
    #[serde(skip)]
    pub subtree_end: usize,
}

impl TypeNode {
    pub fn new(level: u8, ty: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            level,
            type_name: ty.into(),
            name: name.into(),
            byte_size: -1,
            ..Default::default()
        }
    }
    pub fn aligned(&self) -> bool {
        self.meta_flags & 0x4000 != 0
    }
}
#[derive(Debug, Clone)]
/// Immutable preorder arena. Every subtree occupies a contiguous half-open range.
pub struct TypeTree {
    pub(super) nodes: Vec<TypeNode>,
    pub(super) ops: Vec<super::schema::Op>,
    pub(super) strings: Arc<[u8]>,
}
impl TypeTree {
    /// Validate preorder levels and close open subtrees with a single stack pass.
    pub fn new(mut nodes: Vec<TypeNode>) -> Result<Self> {
        let mut stack: Vec<usize> = Vec::new();
        let len = nodes.len();
        if len == 0 {
            return Err(Error::format("empty TypeTree"));
        }
        for i in 0..len {
            let level = nodes[i].level as usize;
            check_limit("tree depth", level, 128)?;
            if level > stack.len()
                || (level == 0 && i > 0)
                || nodes[i].type_name.is_empty()
                || nodes[i].name.is_empty()
            {
                return Err(Error::format(format!("invalid node {i} at level {level}")));
            }
            while stack.len() > level {
                nodes[stack.pop().unwrap()].subtree_end = i;
            }
            nodes[i].subtree_end = len;
            stack.push(i);
        }
        let ops = super::schema::compile(&nodes)?;
        Ok(Self {
            nodes,
            ops,
            strings: Arc::default(),
        })
    }
    pub fn nodes(&self) -> &[TypeNode] {
        &self.nodes
    }
    pub fn string_buffer(&self) -> &[u8] {
        &self.strings
    }
    pub fn children(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let end = self.nodes[i].subtree_end;
        std::iter::successors((i + 1 < end).then_some(i + 1), move |&j| {
            let next = self.nodes[j].subtree_end;
            (next < end).then_some(next)
        })
    }
}
