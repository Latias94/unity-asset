use crate::{
    IndexHandle, IndexPaths, IndexProgressState, IndexState, SearchFields, SearchIndex, Snapshot,
    Writers, extract,
    scan::{self, ScannedFile},
    state, unix_ms_now,
};
use anyhow::{Context, Result};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use tantivy::{TantivyDocument, Term};
use unity_asset_search_core::{normalize_for_match, to_terms};

const PARALLEL_MIN_FILES: usize = 16;
const EXTRACT_CHUNK_SIZE: usize = 256;

/// Return the exclusive writers and wake the queue even if an extractor unwinds.
struct WriterLease<'a> {
    inner: &'a IndexHandle,
    writers: Option<Writers>,
    succeeded: bool,
}

impl Drop for WriterLease<'_> {
    fn drop(&mut self) {
        let Some(mut writers) = self.writers.take() else {
            return;
        };
        if !self.succeeded {
            // A failed second commit can leave a durable first commit. Keep the old
            // published readers and force both stores to be replaced on retry.
            writers.needs_rebuild = true;
            let _ = writers.writer.rollback();
            let _ = writers.refs_writer.rollback();
            self.inner
                .recovery_required
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.inner.progress.store(None);
        *self.inner.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(writers);
        self.inner.ready.notify_one();
    }
}

impl SearchIndex {
    pub fn reindex(&self, paths: &IndexPaths) -> Result<()> {
        self.update(paths, None, false)
    }
    pub fn reindex_full(&self, paths: &IndexPaths) -> Result<()> {
        self.update(paths, None, true)
    }
    pub fn reindex_changed_paths(
        &self,
        paths: &IndexPaths,
        changed_paths: &[PathBuf],
    ) -> Result<()> {
        self.update(paths, Some(changed_paths), false)
    }

    fn update(&self, paths: &IndexPaths, changed: Option<&[PathBuf]>, full: bool) -> Result<()> {
        let inner = &self.inner;
        let slot = inner.slot.lock().unwrap_or_else(|e| e.into_inner());
        let writers = inner
            .ready
            .wait_while(slot, |s| s.is_none())
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let mut lease = WriterLease {
            inner,
            writers,
            succeeded: false,
        };
        let writers = lease.writers.as_mut().expect("active lease");
        let full = full
            || writers.needs_rebuild
            || self.snapshot().state.options_changed(
                inner.options,
                &paths.project_root,
                &paths.scan_roots,
            );
        let operation = if full {
            "full_scan_full"
        } else if changed.is_some() {
            "changed_paths"
        } else {
            "full_scan_incremental"
        };
        let scan_phase = if changed.is_some() && !full {
            "scan_changed_paths"
        } else {
            "scan_project_files"
        };
        let progress = Arc::new(IndexProgressState::new(
            operation,
            [
                scan_phase,
                "build_scripts",
                "index_documents",
                "commit",
                "reload",
            ]
            .map(str::to_owned)
            .into(),
        ));
        inner.progress.store(Some(progress.clone()));
        self.apply(writers, paths, changed, full, &progress)?;
        lease.succeeded = true;
        Ok(())
    }

    fn apply(
        &self,
        w: &mut Writers,
        paths: &IndexPaths,
        changed: Option<&[PathBuf]>,
        full: bool,
        progress: &IndexProgressState,
    ) -> Result<()> {
        let start = Instant::now();
        let inner = &self.inner;
        let old = self.snapshot();
        let mut next = if full {
            IndexState::default()
        } else {
            old.state.clone()
        };
        next.options = inner.options;
        next.project_root.clone_from(&paths.project_root);
        next.scan_roots.clone_from(&paths.scan_roots);
        next.generation = w
            .generation
            .checked_add(1)
            .context("generation exhausted")?;
        let scope = match changed {
            Some(paths_changed) if !full => {
                scan::normalize_watch_paths_for_incremental(paths, paths_changed)
            }
            _ => BTreeSet::from([PathBuf::new()]),
        };
        let mut files = scan::discover(paths, inner.options, &scope, progress)?;
        let removed: BTreeSet<_> = old
            .state
            .files
            .keys()
            .filter(|p| scan::in_scope(Path::new(p), &scope) && !files.contains_key(*p))
            .cloned()
            .collect();
        if !full {
            files.retain(|key, file| {
                scope.contains(Path::new(key))
                    || old.state.files.get(key) != Some(&file.fingerprint)
            });
        }
        let scan_ms = start.elapsed().as_millis();
        for path in &removed {
            next.files.remove(path);
        }
        progress.set_phase(2, false, 0);
        refresh_scripts(
            paths,
            &mut next,
            &old.state,
            &mut files,
            &removed,
            inner.options.extraction_limits,
        )?;
        next.dependents.retain(|_, assets| {
            assets.retain(|p| !removed.contains(p) && !files.contains_key(p));
            !assets.is_empty()
        });
        progress.set_phase(3, true, files.len() as u64);
        if full {
            w.writer.delete_all_documents()?;
            w.refs_writer.delete_all_documents()?;
        } else {
            for path in removed.iter().chain(files.keys()) {
                w.writer
                    .delete_term(Term::from_field_text(inner.fields.id, path));
                w.writer.delete_term(Term::from_field_text(
                    inner.fields.container_source_path,
                    path,
                ));
                w.refs_writer
                    .delete_term(Term::from_field_text(inner.refs_fields.source_id, path));
            }
        }
        let ordered_files: Vec<ScannedFile> = files.values().cloned().collect();
        if ordered_files.len() <= PARALLEL_MIN_FILES {
            for file in &ordered_files {
                let prepared = prepare_file(inner, file, &next)
                    .with_context(|| format!("index {}", file.rel_path))?;
                apply_prepared(w, file, prepared, &mut next)?;
                progress.inc_processed(1);
            }
        } else {
            for chunk in ordered_files.chunks(EXTRACT_CHUNK_SIZE) {
                let prepared_chunk: Result<Vec<PreparedDocument>> = scan::run_in_pool(|| {
                    chunk
                        .par_iter()
                        .map(|file| {
                            prepare_file(inner, file, &next)
                                .with_context(|| format!("index {}", file.rel_path))
                        })
                        .collect()
                });
                for (file, prepared) in chunk.iter().zip(prepared_chunk?) {
                    apply_prepared(w, file, prepared, &mut next)?;
                    progress.inc_processed(1);
                }
            }
        }
        if full || old.state.generation == 0 || !removed.is_empty() || !files.is_empty() {
            progress.set_phase(4, false, 0);
            w.generation = next.generation;
            state::commit(&paths.state_path, &next, &mut w.writer, &mut w.refs_writer)?;
            progress.set_phase(5, false, 0);
            w.reader.reload()?;
            w.refs_reader.reload()?;
            let snapshot = Snapshot::new(w.reader.searcher(), w.refs_reader.searcher(), next);
            inner.published.store(Arc::new(snapshot));
            w.needs_rebuild = false;
            inner
                .recovery_required
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
        progress.mark_updated();
        let present =
            scan::detect_project_ignore_files(&paths.project_root, &scan::supported_ignore_files());
        let mut status = inner.status.lock().unwrap_or_else(|e| e.into_inner());
        status.project_root.clone_from(&paths.project_root);
        status.scan_roots.clone_from(&paths.scan_roots);
        status.project_ignore_files_present = present;
        status.last_scan_ms = Some(scan_ms);
        status.last_index_duration_ms = Some(start.elapsed().as_millis());
        status.last_index_unix_ms = Some(unix_ms_now());
        status.updated_docs = Some(files.len() as u64);
        status.removed_docs = Some(removed.len() as u64);
        status.last_reindex_kind = Some(progress.operation.clone());
        status.last_changed_paths = changed.map(|v| v.len() as u64);
        Ok(())
    }
}

fn refresh_scripts(
    paths: &IndexPaths,
    next: &mut IndexState,
    old: &IndexState,
    files: &mut BTreeMap<String, ScannedFile>,
    removed: &BTreeSet<String>,
    limits: crate::ExtractionLimits,
) -> Result<()> {
    // Remove old GUID mappings before inserting new ones, including both ends
    // of a rename. Unresolved script references stay in the dependency map.
    next.scripts
        .retain(|_, s| !removed.contains(&s.rel_path) && !files.contains_key(&s.rel_path));
    let script_files: Vec<&ScannedFile> = files.values().filter(|f| f.kind == "Script").collect();
    let extract_script = |file: &ScannedFile| -> Result<_> {
        if file.fingerprint.meta_size == 0 {
            return Ok(None);
        }
        let Some(guid) = scan::guid(&file.abs_path) else {
            return Ok(None);
        };
        let source = extract::read_bounded(&file.abs_path, limits.max_field_bytes)?;
        Ok(Some((
            guid,
            extract::csharp::script(
                file,
                &String::from_utf8_lossy(&source),
                limits.max_symbols,
                limits.max_field_bytes,
            ),
        )))
    };
    let extracted_scripts: Result<Vec<_>> = if script_files.len() <= PARALLEL_MIN_FILES {
        script_files.iter().map(|f| extract_script(f)).collect()
    } else {
        scan::run_in_pool(|| script_files.par_iter().map(|f| extract_script(f)).collect())
    };
    for (guid, entry) in extracted_scripts?.into_iter().flatten() {
        next.scripts.insert(guid, entry);
    }
    for (guid, assets) in &next.dependents {
        if old.scripts.get(guid) == next.scripts.get(guid) {
            continue;
        }
        for path in assets {
            if !removed.contains(path) && !files.contains_key(path) {
                files.insert(path.clone(), scan::file_at(paths, path)?);
            }
        }
    }
    Ok(())
}

struct PreparedDocument {
    main_doc: TantivyDocument,
    container_docs: Vec<TantivyDocument>,
    refs_doc: Option<TantivyDocument>,
    scripts: BTreeSet<String>,
}

fn prepare_file(
    inner: &IndexHandle,
    file: &ScannedFile,
    state_snapshot: &IndexState,
) -> Result<PreparedDocument> {
    let fields = &inner.fields;
    let guid = (file.fingerprint.meta_size > 0)
        .then(|| scan::guid(&file.abs_path))
        .flatten();
    let mut data = extract::extract(file, guid.as_deref(), inner.options).unwrap_or_default();
    let mut main_doc = TantivyDocument::default();
    let name = data.primary_name.as_ref().unwrap_or(&file.name);
    main_doc.add_text(fields.id, &file.rel_path);
    main_doc.add_text(fields.guid, guid.as_deref().unwrap_or_default());
    main_doc.add_text(fields.path, &file.rel_path);
    main_doc.add_text(fields.normalized_path, normalize_for_match(&file.rel_path));
    main_doc.add_text(fields.path_terms, to_terms(&file.rel_path));
    main_doc.add_text(fields.name, name);
    main_doc.add_text(fields.name_terms, to_terms(name));
    main_doc.add_text(fields.kind, &file.kind);
    main_doc.add_text(fields.kind_terms, to_terms(&file.kind));
    for path in data.hierarchy {
        main_doc.add_text(fields.hierarchy, &path);
        data.content.push(path);
    }
    let mut symbols = data.symbols.clone();
    for script in &data.scripts {
        if let Some(entry) = state_snapshot.scripts.get(script) {
            data.content.push(entry.terms.clone());
            symbols.extend(entry.symbols.iter().cloned());
        }
    }
    for symbol in symbols {
        main_doc.add_text(fields.symbols, symbol);
    }
    main_doc.add_text(fields.content_terms, to_terms(&data.content.join(" ")));
    let container_docs = data
        .containers
        .into_iter()
        .map(|path| build_bundle_container_doc(fields, &file.rel_path, &path))
        .collect();
    let refs_doc = if data.refs.is_empty() {
        None
    } else {
        let fields = &inner.refs_fields;
        let mut doc = TantivyDocument::default();
        doc.add_text(fields.source_id, &file.rel_path);
        doc.add_text(fields.source_path, &file.rel_path);
        doc.add_text(fields.source_kind, data.source_kind.unwrap_or(&file.kind));
        if let Some(guid) = guid {
            doc.add_text(fields.source_guid, guid);
        }
        for item in data.refs {
            doc.add_text(fields.ref_guid, &item.guid);
            doc.add_text(fields.ref_guid_fileid, format!("{}:{}", item.guid, item.id));
            doc.add_text(fields.occurrences, serde_json::to_string(&item)?);
        }
        Some(doc)
    };
    Ok(PreparedDocument {
        main_doc,
        container_docs,
        refs_doc,
        scripts: data.scripts,
    })
}

fn apply_prepared(
    w: &Writers,
    file: &ScannedFile,
    prepared: PreparedDocument,
    next: &mut IndexState,
) -> Result<()> {
    for script in prepared.scripts {
        next.dependents
            .entry(script)
            .or_default()
            .insert(file.rel_path.clone());
    }
    w.writer.add_document(prepared.main_doc)?;
    for container_doc in prepared.container_docs {
        w.writer.add_document(container_doc)?;
    }
    if let Some(refs_doc) = prepared.refs_doc {
        w.refs_writer.add_document(refs_doc)?;
    }
    next.files.insert(file.rel_path.clone(), file.fingerprint);
    Ok(())
}

fn container_name_from_asset_path(asset_path: &str) -> String {
    let asset_path = asset_path.trim();
    let file_name = asset_path
        .rsplit('/')
        .next()
        .unwrap_or(asset_path)
        .rsplit('\\')
        .next()
        .unwrap_or(asset_path)
        .trim();
    if file_name.is_empty() {
        asset_path.to_string()
    } else {
        file_name.to_string()
    }
}

fn build_bundle_container_doc(
    fields: &SearchFields,
    bundle_rel_path: &str,
    asset_path: &str,
) -> TantivyDocument {
    let asset_path = asset_path.trim();
    let bundle_rel_path = bundle_rel_path.trim();
    let display_name = container_name_from_asset_path(asset_path);

    let mut document = TantivyDocument::default();
    document.add_text(
        fields.id,
        format!("container:{bundle_rel_path}:{asset_path}"),
    );
    document.add_text(fields.guid, "");
    document.add_text(fields.path, asset_path);
    document.add_text(fields.normalized_path, normalize_for_match(asset_path));
    document.add_text(fields.path_terms, to_terms(asset_path));
    document.add_text(fields.name, display_name.clone());
    document.add_text(fields.name_terms, to_terms(&display_name));
    document.add_text(fields.kind, "BundleContainer");
    document.add_text(fields.kind_terms, to_terms("BundleContainer"));
    document.add_text(fields.content_terms, to_terms(bundle_rel_path));
    document.add_text(fields.container_source_path, bundle_rel_path);
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn unwinding_writer_lease_returns_writers_and_recovers_from_poison() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("Assets")).unwrap();
        let paths = IndexPaths::for_project(temp.path().to_owned(), None, None).unwrap();
        let index = SearchIndex::open_or_create(&paths).unwrap();
        let asset = paths.project_root.join("Assets/Before.prefab");
        std::fs::write(&asset, "").unwrap();
        index.reindex(&paths).unwrap();
        let generation = index.snapshot().state.generation;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let writers = index.inner.slot.lock().unwrap().take();
            let _lease = WriterLease {
                inner: &index.inner,
                writers,
                succeeded: false,
            };
            let _poisoned = index.inner.slot.lock().unwrap();
            index
                .inner
                .progress
                .store(Some(Arc::new(IndexProgressState::new(
                    "injected",
                    vec!["extract".into()],
                ))));
            panic!("injected extractor panic");
        }));
        assert!(result.is_err());
        assert!(index.inner.slot.is_poisoned());
        let slot = index.inner.slot.lock().err().unwrap().into_inner();
        assert!(slot.as_ref().unwrap().needs_rebuild);
        drop(slot);
        assert!(index.inner.recovery_required.load(Ordering::Relaxed));
        assert!(index.inner.progress.load().is_none());
        assert_eq!(index.snapshot().state.generation, generation);
        assert_eq!(index.search("Before", 10).unwrap().total_hits, 1);
        std::fs::write(paths.project_root.join("Assets/After.prefab"), "").unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let worker_index = index.clone();
        let worker = std::thread::spawn(move || {
            send.send(worker_index.reindex_changed_paths(&paths, &[]))
                .unwrap()
        });
        receive
            .recv_timeout(std::time::Duration::from_secs(15))
            .expect("writer lease did not release the writer slot")
            .unwrap();
        worker.join().unwrap();
        assert_eq!(index.status().unwrap().indexed_docs, 2);
        assert!(!index.inner.recovery_required.load(Ordering::Relaxed));
        assert!(!index.status().unwrap().indexing);
    }
}
