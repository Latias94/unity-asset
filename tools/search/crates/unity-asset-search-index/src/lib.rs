//! Local Unity search. Each read pins one complete, immutable generation.
mod enrich;
mod extract;
mod models;
mod query;
mod references;
pub mod registry;
mod scan;
mod schema;
mod state;
#[cfg(test)]
mod tests;
mod update;

use anyhow::{Context, Result};
use arc_swap::{ArcSwap, ArcSwapOption};
pub use models::*;
use scan::{detect_project_ignore_files, supported_ignore_files};
use schema::*;
use state::IndexState;
use std::{
    collections::BTreeSet,
    fs,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};
use tantivy::{Index, IndexReader, IndexWriter, Searcher};

pub use scan::guid_for_asset_path;

#[derive(Clone)]
pub struct SearchIndex {
    inner: Arc<IndexHandle>,
}

struct IndexHandle {
    options: SearchIndexOptions,
    fields: SearchFields,
    refs_fields: ReferenceFields,
    published: ArcSwap<Snapshot>,
    progress: ArcSwapOption<IndexProgressState>,
    status: Mutex<StatusResponse>,
    slot: Mutex<Option<Writers>>,
    ready: Condvar,
    recovery_required: AtomicBool,
}

struct Snapshot {
    main: Searcher,
    refs: Searcher,
    state: IndexState,
    directories: Vec<String>,
}

impl Snapshot {
    fn new(main: Searcher, refs: Searcher, state: IndexState) -> Self {
        Self {
            main,
            refs,
            directories: directory_index(&state),
            state,
        }
    }
}

fn directory_index(state: &IndexState) -> Vec<String> {
    let mut directories = BTreeSet::new();
    for path in state.files.keys() {
        let mut current = path.as_str();
        while let Some((parent, _)) = current.rsplit_once('/') {
            if parent.is_empty() {
                break;
            }
            directories.insert(format!("{parent}/"));
            current = parent;
        }
    }
    directories.into_iter().collect()
}

// The active updater takes ownership of the writers. No mutex guard survives
// discovery, extraction, indexing or commit.
struct Writers {
    reader: IndexReader,
    refs_reader: IndexReader,
    writer: IndexWriter,
    refs_writer: IndexWriter,
    generation: u64,
    needs_rebuild: bool,
}
#[derive(Debug)]
struct IndexProgressState {
    operation: String,
    phases: Vec<String>,
    started_unix_ms: u64,
    updated_unix_ms: AtomicU64,
    phase_index: AtomicU32,
    processed: AtomicU64,
    has_total: AtomicBool,
    total: AtomicU64,
}

impl IndexProgressState {
    fn new(operation: impl Into<String>, phases: Vec<String>) -> Self {
        let now = unix_ms_now();
        Self {
            operation: operation.into(),
            phases,
            started_unix_ms: now,
            updated_unix_ms: AtomicU64::new(now),
            phase_index: AtomicU32::new(1),
            processed: AtomicU64::new(0),
            has_total: AtomicBool::new(false),
            total: AtomicU64::new(0),
        }
    }

    fn set_phase(&self, phase_index: u32, has_total: bool, total: u64) {
        let now = unix_ms_now();
        self.phase_index
            .store(phase_index.max(1), Ordering::Relaxed);
        self.processed.store(0, Ordering::Relaxed);
        self.has_total.store(has_total, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.updated_unix_ms.store(now, Ordering::Relaxed);
    }

    fn inc_processed(&self, delta: u64) {
        if delta == 0 {
            return;
        }
        let new = self.processed.fetch_add(delta, Ordering::Relaxed) + delta;
        if new.is_multiple_of(256) {
            self.updated_unix_ms.store(unix_ms_now(), Ordering::Relaxed);
        }
    }

    fn mark_updated(&self) {
        self.updated_unix_ms.store(unix_ms_now(), Ordering::Relaxed);
    }

    fn snapshot(&self) -> IndexProgress {
        let phase_index = self.phase_index.load(Ordering::Relaxed).max(1);
        let phase = self
            .phases
            .get(phase_index.saturating_sub(1) as usize)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());
        IndexProgress {
            operation: self.operation.clone(),
            phase,
            phase_index,
            phase_count: self.phases.len().try_into().unwrap_or(u32::MAX),
            phases: self.phases.clone(),
            processed: self.processed.load(Ordering::Relaxed),
            total: self.total.load(Ordering::Relaxed),
            has_total: self.has_total.load(Ordering::Relaxed),
            started_unix_ms: self.started_unix_ms,
            updated_unix_ms: self.updated_unix_ms.load(Ordering::Relaxed),
        }
    }
}

fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

impl SearchIndex {
    pub fn open_or_create(paths: &IndexPaths) -> Result<Self> {
        Self::open_or_create_with_options(paths, SearchIndexOptions::default())
    }

    pub fn open_or_create_with_options(
        paths: &IndexPaths,
        options: SearchIndexOptions,
    ) -> Result<Self> {
        fs::create_dir_all(&paths.index_root_dir).with_context(|| {
            format!("create index root dir: {}", paths.index_root_dir.display())
        })?;
        fs::create_dir_all(&paths.index_data_dir).with_context(|| {
            format!("create index data dir: {}", paths.index_data_dir.display())
        })?;
        fs::create_dir_all(&paths.refs_index_data_dir).with_context(|| {
            format!(
                "create refs index data dir: {}",
                paths.refs_index_data_dir.display()
            )
        })?;

        let schema = build_schema();
        let index = Index::open_in_dir(&paths.index_data_dir)
            .or_else(|_| Index::create_in_dir(&paths.index_data_dir, schema.clone()))?;

        let schema = index.schema();
        let fields = build_fields(&schema);
        let reader: IndexReader = index
            .reader_builder()
            .reload_policy(tantivy::ReloadPolicy::Manual)
            .try_into()?;

        let writer = index
            .writer_with_num_threads(4, 128 * 1024 * 1024)
            .context("create index writer")?;

        let refs_schema = build_refs_schema();
        let refs_index = Index::open_in_dir(&paths.refs_index_data_dir)
            .or_else(|_| Index::create_in_dir(&paths.refs_index_data_dir, refs_schema.clone()))?;
        let refs_schema = refs_index.schema();
        let refs_fields = build_refs_fields(&refs_schema);
        let refs_reader: IndexReader = refs_index
            .reader_builder()
            .reload_policy(tantivy::ReloadPolicy::Manual)
            .try_into()?;
        let refs_writer = refs_index
            .writer_with_num_threads(2, 64 * 1024 * 1024)
            .context("create refs index writer")?;

        let (state, stale) = state::load(&paths.state_path, &index, &refs_index)?;

        let ignore_files_supported = supported_ignore_files();
        let project_ignore_files_present =
            detect_project_ignore_files(&paths.project_root, &ignore_files_supported);

        let status = StatusResponse {
            project_root: paths.project_root.clone(),
            index_root_dir: paths.index_root_dir.clone(),
            index_data_dir: paths.index_data_dir.clone(),
            scan_roots: paths.scan_roots.clone(),
            ignore_files_supported,
            project_ignore_files_present,
            indexed_files: 0,
            indexed_docs: 0,
            indexed_scripts: 0,
            indexed_ref_sources: 0,
            last_index_duration_ms: None,
            last_index_unix_ms: None,
            indexing: false,
            last_scan_ms: None,
            updated_docs: None,
            removed_docs: None,
            last_reindex_kind: None,
            last_changed_paths: None,
            fallback_count: 0,
            last_fallback_reason: None,
            last_fallback_unix_ms: None,
            index_bundle_container_entries: options.index_bundle_container_entries,
            max_bundle_container_entries_per_bundle: options
                .max_bundle_container_entries_per_bundle
                .try_into()
                .unwrap_or(u64::MAX),
            respect_ignore_files: options.respect_ignore_files,
            respect_project_gitignore: options.respect_project_gitignore,
            recovery_required: stale,
            watcher_healthy: true,
            last_watcher_error: None,
            progress: None,
        };

        let snapshot = Snapshot::new(reader.searcher(), refs_reader.searcher(), state);
        let writers = Writers {
            reader,
            refs_reader,
            writer,
            refs_writer,
            generation: snapshot.state.generation,
            needs_rebuild: stale,
        };
        let this = Self {
            inner: Arc::new(IndexHandle {
                options,
                fields,
                refs_fields,
                published: ArcSwap::from_pointee(snapshot),
                progress: ArcSwapOption::empty(),
                status: Mutex::new(status),
                slot: Mutex::new(Some(writers)),
                ready: Condvar::new(),
                recovery_required: AtomicBool::new(stale),
            }),
        };
        if stale {
            this.reindex_full(paths)?;
        }
        Ok(this)
    }
    fn snapshot(&self) -> Arc<Snapshot> {
        self.inner.published.load_full()
    }
    pub fn status(&self) -> Result<StatusResponse> {
        let mut status = self
            .inner
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let view = self.snapshot();
        status.indexed_files = view.state.files.len() as u64;
        status.indexed_docs = view.main.num_docs();
        status.indexed_scripts = view.state.scripts.len() as u64;
        status.indexed_ref_sources = view.refs.num_docs();
        status.progress = self.inner.progress.load().as_ref().map(|p| p.snapshot());
        status.indexing = status.progress.is_some();
        status.recovery_required = self.inner.recovery_required.load(Ordering::Relaxed);
        Ok(status)
    }
    pub fn options_changed(&self) -> bool {
        let status = self.inner.status.lock().unwrap_or_else(|e| e.into_inner());
        self.snapshot().state.options_changed(
            self.inner.options,
            &status.project_root,
            &status.scan_roots,
        )
    }
    pub fn note_fallback(&self, reason: &str) -> Result<()> {
        let mut status = self.inner.status.lock().unwrap_or_else(|e| e.into_inner());
        status.fallback_count = status.fallback_count.saturating_add(1);
        status.last_fallback_reason = Some(reason.to_string());
        status.last_fallback_unix_ms = Some(unix_ms_now());
        Ok(())
    }

    pub fn note_reindex_summary(&self, kind: &str, changed_paths: Option<u64>) -> Result<()> {
        let mut status = self.inner.status.lock().unwrap_or_else(|e| e.into_inner());
        status.last_reindex_kind = Some(kind.to_string());
        status.last_changed_paths = changed_paths;
        Ok(())
    }
}
