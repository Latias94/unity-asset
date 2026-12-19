//! Deterministic preflight and per-file atomic replacement.
use crate::{
    binary::{
        BinaryWriter, BundleEdits, BundleWriter, PackerOptions, SerializedFileEdits,
        SerializedFileWriter, UnityPyPacker,
        typetree::{DecodeOptions, SchemaCoverage},
    },
    *,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveTarget {
    ExportDir(PathBuf),
    InPlace,
}
#[derive(Debug)]
pub struct SavePlan {
    outputs: BTreeMap<PathBuf, (SourceId, Vec<u8>)>,
    in_place: bool,
}
impl SavePlan {
    pub fn paths(&self) -> impl ExactSizeIterator<Item = &Path> {
        self.outputs.keys().map(PathBuf::as_path)
    }
    pub fn bytes(&self, path: impl AsRef<Path>) -> Option<&[u8]> {
        self.outputs
            .get(path.as_ref())
            .map(|(_, bytes)| bytes.as_slice())
    }
    /// Only exports may be written independently of the owning environment.
    pub fn write(&self) -> Result<()> {
        if self.in_place {
            return Err(Error::conflict(
                "use Environment::commit_in_place to refresh sources",
            ));
        }
        self.publish(|_, _| {})
    }
    fn publish(&self, mut committed: impl FnMut(&Path, SourceId)) -> Result<()> {
        let mut pending = Vec::new();
        for (path, (id, bytes)) in &self.outputs {
            pending.push((path, *id, stage(path, bytes)?));
        }
        let mut done = Vec::new();
        for (path, id, tmp) in pending {
            if let Err(e) = tmp.replace(path) {
                return Err(Error::Io(std::io::Error::new(
                    e.kind(),
                    format!(
                        "replace failed for {}: {e}; already committed: {done:?}",
                        path.display()
                    ),
                )));
            }
            done.push(path);
            committed(path, id);
        }
        Ok(())
    }
}
impl Environment {
    pub fn plan_save(&self, changes: &ChangeSet, target: SaveTarget) -> Result<SavePlan> {
        self.plan_save_with_packer(
            changes,
            target,
            PackerOptions {
                packer: UnityPyPacker::Original,
            },
        )
    }
    pub fn plan_save_with_packer(
        &self,
        changes: &ChangeSet,
        target: SaveTarget,
        packer: PackerOptions,
    ) -> Result<SavePlan> {
        changes.validate(self)?;
        let affected: BTreeSet<_> = changes
            .changed_objects()
            .map(ObjectId::source)
            .chain(changes.externals.keys().map(|k| k.0))
            .chain(changes.cabs.keys().map(|k| k.0))
            .collect();
        let mut paths = BTreeMap::new();
        let mut keys = BTreeSet::new();
        let mut inputs = BTreeSet::new();
        if matches!(target, SaveTarget::ExportDir(_)) {
            for source in self.sources().iter().filter(|s| !s.memory_only) {
                inputs.insert(destination_key(source.origin.path())?);
            }
        }
        for id in affected {
            let src = self.source(id)?;
            let path = src.origin.path();
            let destination = match &target {
                SaveTarget::InPlace => {
                    if src.memory_only
                        || src.origin.entry().is_some()
                        || path.extension().is_some_and(|e| e == "split0")
                    {
                        return Err(Error::unsupported(
                            "export memory, archive, WebFile or split entries to a directory",
                        ));
                    }
                    if !src
                        .fingerprint
                        .is_some_and(|fp| fp.matches(path).unwrap_or(false))
                    {
                        return Err(Error::conflict(format!(
                            "source changed or unavailable since load: {}",
                            path.display()
                        )));
                    }
                    path.to_owned()
                }
                SaveTarget::ExportDir(dir) => {
                    let rel = self
                        .project_index()
                        .and_then(|p| path.strip_prefix(p.root()).ok())
                        .unwrap_or_else(|| Path::new(path.file_name().unwrap_or_default()));
                    let mut out = dir.join(rel);
                    if let Some(entry) = src.origin.entry() {
                        let name = store::basename(entry);
                        if name.is_empty() || name == "." || name == ".." || name.contains(':') {
                            return Err(Error::invalid_data("invalid entry name"));
                        }
                        out.push(name)
                    }
                    if out.extension().is_some_and(|e| e == "split0") {
                        out.set_extension("");
                    }
                    out
                }
            };
            let key = destination_key(&destination)?;
            if inputs.contains(&key) {
                return Err(Error::conflict("export would overwrite a loaded input"));
            }
            if !keys.insert(key) {
                return Err(Error::conflict(format!(
                    "duplicate output {}",
                    destination.display()
                )));
            }
            paths.insert(destination, id);
        }
        for key in &keys {
            if key.ancestors().skip(1).any(|p| keys.contains(p)) {
                return Err(Error::conflict(format!(
                    "file/directory collision at {}",
                    key.display()
                )));
            }
        }
        let mut outputs = BTreeMap::new();
        for (path, id) in paths {
            outputs.insert(
                path,
                (id, encode_source(self, self.source(id)?, changes, packer)?),
            );
        }
        Ok(SavePlan {
            outputs,
            in_place: target == SaveTarget::InPlace,
        })
    }
    pub fn commit_in_place(&mut self, changes: &ChangeSet) -> Result<()> {
        let plan = self.plan_save(changes, SaveTarget::InPlace)?;
        let mut ready = BTreeMap::new();
        for (id, data) in plan.outputs.values() {
            let old = self.source(*id)?;
            let mut new =
                Source::parse(old.origin.clone(), data.clone().into(), self.store.limits)?;
            new.id = *id;
            new.is_dependency = old.is_dependency;
            ready.insert(*id, new);
        }
        let mut updated = Vec::new();
        let result = plan.publish(|path, id| {
            self.store.entries[id.0 as usize] = ready.remove(&id).unwrap();
            self.store.revision += 1;
            updated.push((path.to_owned(), id.0 as usize));
        });
        let refresh = (|| -> Result<()> {
            if let Some(index) = self.project.as_mut() {
                for (path, _) in &updated {
                    if index.get(path).is_some() {
                        index.update_path(path)?;
                    }
                }
            }
            self.dependencies(updated.iter().map(|(_, i)| *i))
        })();
        result?;
        refresh.map_err(|e| Error::conflict(format!("committed {updated:?}, refresh failed: {e}")))
    }
}

/// Resolve existing links and normalize missing components for collision checks.
/// This comparison key must never be used as the actual write destination.
pub fn destination_key(path: &Path) -> Result<PathBuf> {
    use std::path::Component;
    let absolute = std::path::absolute(path)?;
    let mut ancestor = absolute.as_path();
    let mut key = loop {
        match ancestor.canonicalize() {
            Ok(real) => break real,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor.parent().ok_or(e)?;
            }
            Err(e) => return Err(e.into()),
        }
    };
    for part in absolute.strip_prefix(ancestor).unwrap().components() {
        match part {
            Component::CurDir => continue,
            Component::ParentDir => {
                key.pop();
            }
            Component::Normal(name) => {
                key.push(name);
                // A lexical '..' can lead back into a directory with links.
                if key.is_symlink() {
                    key = key.canonicalize()?;
                }
            }
            _ => return Err(Error::invalid_data("invalid destination component")),
        }
    }
    if cfg!(any(windows, target_os = "macos"))
        && let Some(s) = key.to_str()
    {
        return Ok(PathBuf::from(s.to_lowercase()));
    }
    Ok(key)
}

fn encode_source(
    env: &Environment,
    src: &Source,
    changes: &ChangeSet,
    packer: PackerOptions,
) -> Result<Vec<u8>> {
    let mut objects = changes
        .objects
        .iter()
        .filter(|(id, _)| id.source() == src.id);
    if src.kind == FileKind::Yaml {
        // Clone the CST only once per output. PatchWriter compares against original spans.
        let mut doc = src.document()?.clone();
        for (id, class) in objects {
            let anchor = id.path_id();
            let original = &doc
                .get(anchor)
                .ok_or_else(|| Error::not_found("anchor"))?
                .class;
            if !original.properties().keys().eq(class.properties().keys()) {
                doc.edit_entry(anchor, |c| c.clone_from(class))?;
            } else {
                for (k, v) in class.properties() {
                    if doc.get(anchor).unwrap().class.get(k) != Some(v) {
                        doc.set_field(anchor, k, v.clone())?;
                    }
                }
            }
        }
        return Ok(doc.to_yaml_string().into_bytes());
    }
    let mut files = BTreeMap::<usize, SerializedFileEdits>::new();
    for (id, class) in &mut objects {
        let (_, i) = id.file()?;
        let file = src.serialized_file(i)?;
        let path = id.path_id();
        let handle = file
            .object(path)
            .ok_or_else(|| Error::not_found("object"))?;
        let schema = handle.schema(env.options())?;
        if schema.coverage != SchemaCoverage::Complete
            || src.decoded(i, path, env.options())?.coverage != SchemaCoverage::Complete
        {
            return Err(Error::unsupported("incomplete schema"));
        }
        let mut writer = BinaryWriter::new(file.header().endian);
        schema.tree.encode(
            &mut writer,
            &UnityValue::object(class.properties().clone()),
            DecodeOptions {
                ref_types: Some(file.ref_lookup()),
                ..Default::default()
            },
        )?;
        files
            .entry(i)
            .or_default()
            .set_object_bytes(path, writer.into_bytes());
    }
    for (&(s, i), list) in &changes.externals {
        if s == src.id {
            for external in list {
                files.entry(i).or_default().add_external(external.clone());
            }
        }
    }
    let mut edits = BundleEdits::new();
    for (i, changes) in files {
        let bytes = SerializedFileWriter::save(src.serialized_file(i)?, &changes)?;
        if src.bundle().is_none() {
            return Ok(bytes);
        }
        edits.replace_file_bytes(src.file_name(i), bytes);
    }
    for ((s, _), cab) in &changes.cabs {
        if *s == src.id {
            edits.add_cab(cab.clone())
        }
    }
    BundleWriter::save(
        src.bundle().ok_or_else(|| Error::not_found("bundle"))?,
        &edits,
        packer,
    )
}
struct StagedFile(PathBuf);
impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}
impl StagedFile {
    fn replace(mut self, path: &Path) -> std::io::Result<()> {
        fs::rename(&self.0, path)?;
        self.0.clear();
        Ok(())
    }
}
/// Write and sync a sibling temporary file before replacing the destination.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    Ok(stage(path, bytes)?.replace(path)?)
}
fn stage(path: &Path, bytes: &[u8]) -> Result<StagedFile> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .ok_or_else(|| Error::invalid_data("output directory"))?;
    fs::create_dir_all(parent)?;
    let (tmp, mut f) = loop {
        let p = parent.join(format!(
            ".unity-{}-{}.tmp",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        match File::create_new(&p) {
            Ok(f) => break (p, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    };
    let tmp = StagedFile(tmp);
    let result = f.write_all(bytes).and_then(|()| f.sync_all());
    drop(f);
    result?;
    Ok(tmp)
}
