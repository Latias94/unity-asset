use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use unity_asset_search_core::{HighlightRange, MatchKind, SearchDiagnostic};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub guid: Option<String>,
    pub path: String,
    pub name: String,
    pub kind: String,
    pub stable_id: String,
    pub location: Location,
    pub score: f32,
    pub match_kind: MatchKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_hierarchy_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_script_symbols: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlight_path_ranges: Vec<HighlightRange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlight_name_ranges: Vec<HighlightRange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight_name: Option<String>,
    #[serde(skip)]
    pub(crate) rank_fuzzy_score: i64,
    #[serde(skip)]
    pub(crate) rank_field_boost: f32,
    #[serde(skip)]
    pub(crate) rank_stage: u8,
    #[serde(skip)]
    pub(crate) rank_bm25: f32,
    #[serde(skip)]
    pub(crate) rank_normalized_path: String,
    #[serde(skip)]
    pub(crate) rank_normalized_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Location {
    /// Zero-based directory node in the source AssetBundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_file_index: Option<u32>,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_id: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub query: String,
    pub took_ms: u128,
    pub total_hits: usize,
    pub fallback_used: bool,
    pub diagnostics: SearchDiagnostic,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceHit {
    pub source_path: String,
    pub source_kind: String,
    pub stable_id: String,
    pub location: Location,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contexts: Vec<ReferenceContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ReferenceObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceContext {
    /// Zero-based directory node in the source AssetBundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_file_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_file_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_class_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_file_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hierarchy_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_column: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceObject {
    /// Zero-based directory node in the source AssetBundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_file_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_file_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_class_id: Option<u32>,
    pub stable_id: String,
    pub location: Location,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hierarchy_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_hints: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferencesResponse {
    pub guid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<ReferenceDirection>,
    pub took_ms: u128,
    pub total_hits: usize,
    pub generation: u64,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub hits: Vec<ReferenceHit>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReferenceDirection {
    Incoming,
    Outgoing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuggestResponse {
    pub prefix: String,
    pub took_ms: u128,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexProgress {
    pub operation: String,
    pub phase: String,
    pub phase_index: u32,
    pub phase_count: u32,
    pub phases: Vec<String>,
    pub processed: u64,
    pub total: u64,
    pub has_total: bool,
    pub started_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    pub project_root: PathBuf,
    pub index_root_dir: PathBuf,
    pub index_data_dir: PathBuf,
    pub scan_roots: Vec<PathBuf>,
    pub ignore_files_supported: Vec<String>,
    pub project_ignore_files_present: Vec<String>,
    #[serde(default)]
    pub indexed_files: u64,
    pub indexed_docs: u64,
    pub indexed_scripts: u64,
    pub indexed_ref_sources: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_index_duration_ms: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_index_unix_ms: Option<u64>,
    pub indexing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_scan_ms: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_docs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed_docs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reindex_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_changed_paths: Option<u64>,
    #[serde(default)]
    pub fallback_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fallback_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fallback_unix_ms: Option<u64>,
    #[serde(default)]
    pub index_bundle_container_entries: bool,
    #[serde(default)]
    pub max_bundle_container_entries_per_bundle: u64,
    #[serde(default)]
    pub respect_ignore_files: bool,
    #[serde(default)]
    pub respect_project_gitignore: bool,
    #[serde(default)]
    pub recovery_required: bool,
    #[serde(default)]
    pub watcher_healthy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_watcher_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<IndexProgress>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractionLimits {
    pub max_objects: usize,
    pub max_depth: usize,
    pub max_refs: usize,
    pub max_symbols: usize,
    pub max_field_bytes: usize,
    pub max_container_entries: usize,
}

impl Default for ExtractionLimits {
    fn default() -> Self {
        Self {
            max_objects: 200_000,
            max_depth: 64,
            max_refs: 500_000,
            max_symbols: 4_096,
            max_field_bytes: 1_048_576,
            max_container_entries: 50_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct IndexPaths {
    pub project_root: PathBuf,
    pub index_root_dir: PathBuf,
    pub index_data_dir: PathBuf,
    pub refs_index_data_dir: PathBuf,
    pub scan_roots: Vec<PathBuf>,
    pub state_path: PathBuf,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchIndexOptions {
    pub index_bundle_container_entries: bool,
    pub max_bundle_container_entries_per_bundle: usize,
    pub respect_ignore_files: bool,
    pub respect_project_gitignore: bool,
    #[serde(default)]
    pub extraction_limits: ExtractionLimits,
}

impl Default for SearchIndexOptions {
    fn default() -> Self {
        Self {
            index_bundle_container_entries: false,
            max_bundle_container_entries_per_bundle: 50_000,
            respect_ignore_files: true,
            respect_project_gitignore: true,
            extraction_limits: ExtractionLimits::default(),
        }
    }
}

impl IndexPaths {
    pub fn for_project(
        project_root: PathBuf,
        index_root_dir: Option<PathBuf>,
        scan_roots: Option<Vec<PathBuf>>,
    ) -> Result<Self> {
        let project_root = project_root
            .canonicalize()
            .with_context(|| format!("project root does not exist: {}", project_root.display()))?;

        let index_root_dir = match index_root_dir {
            Some(p) => crate::scan::canonicalize_best_effort(&std::path::absolute(p)?),
            None => default_index_dir(&project_root),
        };

        let scan_roots = match scan_roots {
            Some(roots) if !roots.is_empty() => roots,
            _ => default_scan_roots(&project_root),
        };
        let scan_roots = normalize_scan_roots(&project_root, scan_roots)?;

        let index_data_dir = index_root_dir.join("tantivy-v5");
        let refs_index_data_dir = index_root_dir.join("refs-tantivy-v3");
        let state_path = index_root_dir.join("state-v5.json");

        Ok(Self {
            project_root,
            index_root_dir,
            index_data_dir,
            refs_index_data_dir,
            scan_roots,
            state_path,
        })
    }
}

fn default_index_dir(project_root: &Path) -> PathBuf {
    let library = project_root.join("Library");
    if library.is_dir() {
        library.join("unity-asset-search")
    } else {
        project_root.join(".unity-asset-search")
    }
}

pub(crate) fn default_scan_roots(project_root: &Path) -> Vec<PathBuf> {
    let assets = project_root.join("Assets");
    if !assets.is_dir() {
        return vec![project_root.to_path_buf()];
    }

    let mut roots = Vec::new();
    let candidates = [
        project_root.join("Assets"),
        project_root.join("Packages"),
        project_root.join("ProjectSettings"),
    ];
    for candidate in candidates {
        if candidate.is_dir() {
            roots.push(candidate);
        }
    }

    if roots.is_empty() {
        vec![project_root.to_path_buf()]
    } else {
        roots
    }
}

pub(crate) fn normalize_scan_roots(
    project_root: &Path,
    roots: Vec<PathBuf>,
) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for root in roots {
        let root = if root.is_absolute() {
            root
        } else {
            project_root.join(root)
        };
        let root = root
            .canonicalize()
            .with_context(|| format!("scan root does not exist: {}", root.display()))?;
        if !root.starts_with(project_root) {
            return Err(anyhow!(
                "scan root must be inside project root: {}",
                root.display()
            ));
        }
        out.push(root);
    }
    out.sort();
    out.dedup();
    Ok(out)
}
