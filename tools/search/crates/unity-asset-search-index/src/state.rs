use crate::{SearchIndexOptions, scan::Fingerprint};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tantivy::{Index, IndexWriter};
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct IndexState {
    pub(crate) generation: u64,
    #[serde(default)]
    pub(crate) project_root: PathBuf,
    #[serde(default)]
    pub(crate) scan_roots: Vec<PathBuf>,
    pub(crate) dependents: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    pub(crate) options: SearchIndexOptions,
    pub(crate) files: BTreeMap<String, Fingerprint>,
    #[serde(default)]
    pub(crate) scripts: BTreeMap<String, ScriptGuidEntry>,
}

impl IndexState {
    pub(crate) fn options_changed(
        &self,
        options: SearchIndexOptions,
        project: &Path,
        roots: &[PathBuf],
    ) -> bool {
        // A fresh index still permits an initial path-only request.
        self.options != options
            || (self.generation != 0 && (self.project_root != project || self.scan_roots != roots))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ScriptGuidEntry {
    pub(crate) rel_path: String,
    pub(crate) fingerprint: Fingerprint,
    pub(crate) terms: String,
    #[serde(default)]
    pub(crate) symbols: Vec<String>,
}

/// A missing or stale manifest must never authorize incremental updates to a
/// partially committed pair. Rebuild both stores before publishing a reader.
pub(crate) fn load(path: &Path, main: &Index, refs: &Index) -> Result<(IndexState, bool)> {
    let a = main.load_metas()?.payload;
    let b = refs.load_metas()?.payload;
    // A matching v3 pair is safe to read with --no-auto-reindex. Its missing
    // scope forces a rebuild on the first update, including path-only updates.
    let manifest = match fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && a.is_some() && a == b => {
            fs::read(path.with_file_name("state-v3.json"))
        }
        result => result,
    };
    let state = match manifest {
        Ok(bytes) => serde_json::from_slice::<IndexState>(&bytes).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && a.is_none() && b.is_none() => {
            return Ok((IndexState::default(), false));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if let Some(state) = state
        && a == b
        && a == Some(state.generation.to_string())
    {
        return Ok((state, false));
    }
    // Start above both durable commits, even when the manifest was lost.
    let generation = [a, b]
        .into_iter()
        .flatten()
        .filter_map(|s| s.parse::<u64>().ok())
        .max()
        .unwrap_or_default();
    Ok((
        IndexState {
            generation,
            ..Default::default()
        },
        true,
    ))
}

pub(crate) fn commit(
    path: &Path,
    state: &IndexState,
    main: &mut IndexWriter,
    refs: &mut IndexWriter,
) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = std::io::BufWriter::new(fs::File::create(&tmp)?);
    serde_json::to_writer(&mut file, state)?;
    file.flush()?;
    file.get_ref().sync_all()?;
    drop(file);
    let generation = state.generation.to_string();
    let mut a = main.prepare_commit()?;
    a.set_payload(&generation);
    let mut b = refs.prepare_commit()?;
    b.set_payload(&generation);
    a.commit()?;
    b.commit()?;
    fs::rename(tmp, path)?;
    Ok(())
}
