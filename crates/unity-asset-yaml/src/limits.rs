#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YamlLimits {
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_output_bytes: usize,
}

impl Default for YamlLimits {
    fn default() -> Self {
        Self {
            max_depth: 128,
            max_nodes: 2_000_000,
            max_output_bytes: 512 * 1024 * 1024,
        }
    }
}
