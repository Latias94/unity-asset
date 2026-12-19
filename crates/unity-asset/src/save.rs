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
        for (path, (_, data)) in &self.outputs {
            atomic_write(path, data)?
        }
        Ok(())
    }
}
impl Environment {
    pub fn plan_save(&self, changes: &ChangeSet, target: SaveTarget) -> Result<SavePlan> {
        changes.validate(self)?;
        let affected: BTreeSet<_> = changes
            .changed_objects()
            .map(ObjectId::source)
            .chain(changes.externals.keys().map(|k| k.0))
            .chain(changes.cabs.keys().map(|k| k.0))
            .collect();
        let mut paths = BTreeMap::new();
        let mut keys = BTreeSet::new();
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
                    if let Ok(real) = out.canonicalize() {
                        if self.sources().iter().any(|s| s.origin.path() == real) {
                            return Err(Error::conflict("export would overwrite a loaded input"));
                        }
                    }
                    out
                }
            };
            let key = if cfg!(windows) {
                PathBuf::from(destination.to_string_lossy().to_lowercase())
            } else {
                destination.clone()
            };
            if !keys.insert(key) {
                return Err(Error::conflict(format!(
                    "duplicate output {}",
                    destination.display()
                )));
            }
            paths.insert(destination, id);
        }
        let mut outputs = BTreeMap::new();
        for (path, id) in paths {
            outputs.insert(path, (id, encode_source(self, self.source(id)?, changes)?));
        }
        Ok(SavePlan {
            outputs,
            in_place: target == SaveTarget::InPlace,
        })
    }
    pub fn commit_in_place(&mut self, changes: &ChangeSet) -> Result<()> {
        let plan = self.plan_save(changes, SaveTarget::InPlace)?;
        let mut ready = Vec::new();
        for (path, (id, data)) in plan.outputs {
            let old = self.source(id)?;
            let mut new = Source::parse(old.origin.clone(), data.clone().into())?;
            new.id = id;
            new.is_dependency = old.is_dependency;
            ready.push((path, data, new));
        }
        for (path, data, source) in ready {
            atomic_write(&path, &data)?;
            let i = source.id.0 as usize;
            self.store.entries[i] = source;
            self.store.revision += 1;
            if let Some(index) = self.project.as_mut() {
                if index.get(&path).is_some() {
                    index.update_path(path)?;
                }
            }
        }
        Ok(())
    }
}
fn encode_source(env: &Environment, src: &Source, changes: &ChangeSet) -> Result<Vec<u8>> {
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
        PackerOptions {
            packer: UnityPyPacker::Original,
        },
    )
}
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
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
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    Ok(result?)
}
