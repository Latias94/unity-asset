//! Deterministic preflight and per-file atomic replacement.
use crate::{
    binary::{
        BinaryWriter, BundleEdits, BundleWriter, PackerOptions, SerializedFileEdits,
        SerializedFileWriter, UnityPyPacker,
        typetree::{DecodeOptions, SchemaCoverage},
    },
    store::DiskFile,
    *,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveTarget {
    ExportDir(PathBuf),
    InPlace,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavePhase {
    Stage,
    Revalidate,
    Replace,
    SyncDirectory,
    Refresh,
}
#[derive(Debug)]
pub struct SaveFailure {
    pub phase: SavePhase,
    /// The output associated with the error, if it is path-specific.
    pub failed: Option<PathBuf>,
    /// Renamed outputs, including the failed path if a later phase failed.
    pub committed: Vec<PathBuf>,
    /// Unreplaced outputs other than the failed path.
    pub pending: Vec<PathBuf>,
    pub error: Box<Error>,
}
impl fmt::Display for SaveFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "save {:?} failed", self.phase)?;
        if let Some(path) = &self.failed {
            write!(formatter, " for {}", path.display())?;
        }
        write!(
            formatter,
            ": {}; already committed: {:?}; pending: {:?}",
            self.error, self.committed, self.pending
        )
    }
}
impl std::error::Error for SaveFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.error)
    }
}
impl From<SaveFailure> for Error {
    fn from(failure: SaveFailure) -> Self {
        match &*failure.error {
            Self::Io(error) => Self::Io(std::io::Error::new(error.kind(), failure)),
            _ => Self::conflict(failure.to_string()),
        }
    }
}
#[derive(Debug)]
struct PlannedOutput {
    source: SourceId,
    bytes: Vec<u8>,
    key: PathBuf,
    previous: Option<DiskFile>,
}
#[derive(Debug)]
pub struct SavePlan {
    outputs: BTreeMap<PathBuf, PlannedOutput>,
    inputs: BTreeMap<PathBuf, (PathBuf, Option<DiskFile>)>,
    in_place: Option<(Arc<()>, u64, u64)>,
}
impl SavePlan {
    pub fn paths(&self) -> impl ExactSizeIterator<Item = &Path> {
        self.outputs.keys().map(PathBuf::as_path)
    }
    pub fn bytes(&self, path: impl AsRef<Path>) -> Option<&[u8]> {
        self.outputs
            .get(path.as_ref())
            .map(|output| output.bytes.as_slice())
    }
    /// Only exports may be written independently of the owning environment.
    pub fn write(&self) -> Result<()> {
        if self.in_place.is_some() {
            return Err(Error::conflict(
                "use Environment::commit_in_place to refresh sources",
            ));
        }
        self.publish(|_, _| {}).map_err(Into::into)
    }
    pub fn commit(&mut self, env: &mut Environment) -> Result<()> {
        self.commit_detailed(env).map_err(Into::into)
    }
    /// Replace staged files after checking for drift. Replacement is atomic per
    /// file, not as a batch. Files renamed before a failure are not rolled back.
    pub fn commit_detailed(
        &mut self,
        env: &mut Environment,
    ) -> std::result::Result<(), SaveFailure> {
        let Some((identity, source_revision, schema_revision)) = &self.in_place else {
            return self.publish(|_, _| {});
        };
        if !Arc::ptr_eq(identity, &env.identity)
            || *source_revision != env.source_revision()
            || *schema_revision != env.schema_revision()
        {
            return Err(self.failure(
                SavePhase::Revalidate,
                None,
                Vec::new(),
                Error::conflict("save plan belongs to another environment or revision"),
            ));
        }
        let mut ready = BTreeMap::new();
        for (path, output) in &self.outputs {
            let prepare = || -> Result<Source> {
                let old = env.source(output.source)?;
                let mut new = Source::parse(
                    old.origin.clone(),
                    output.bytes.clone().into(),
                    env.store.limits,
                )?;
                new.id = old.id;
                new.is_dependency = old.is_dependency;
                Ok(new)
            };
            let new = prepare()
                .map_err(|error| self.failure(SavePhase::Stage, Some(path), Vec::new(), error))?;
            ready.insert(output.source, new);
        }
        let mut updated = Vec::new();
        let result = self.publish(|path, id| {
            env.store.entries[id.0 as usize] = ready.remove(&id).unwrap();
            env.store.revision += 1;
            updated.push(path.to_owned());
        });
        let mut refresh_failure = None;
        for path in &updated {
            let refresh = (|| -> Result<()> {
                if let Some(index) = env.project.as_mut()
                    && index.get(path).is_some()
                {
                    index.update_path(path)?;
                }
                env.dependencies([self.outputs[path].source.0 as usize])
            })();
            if let Err(error) = refresh {
                refresh_failure.get_or_insert((path.clone(), error));
            }
        }
        result?;
        if let Some((path, error)) = refresh_failure {
            return Err(self.failure(SavePhase::Refresh, Some(&path), updated, error));
        }
        Ok(())
    }

    fn failure(
        &self,
        phase: SavePhase,
        failed: Option<&Path>,
        committed: Vec<PathBuf>,
        error: Error,
    ) -> SaveFailure {
        let pending = self
            .outputs
            .keys()
            .filter(|path| Some(path.as_path()) != failed && committed.binary_search(path).is_err())
            .cloned()
            .collect();
        SaveFailure {
            phase,
            failed: failed.map(Path::to_owned),
            committed,
            pending,
            error: Box::new(error),
        }
    }

    fn stage_all(&self) -> std::result::Result<Vec<StagedFile>, SaveFailure> {
        self.outputs
            .iter()
            .map(|(path, output)| {
                let permissions = output.previous.as_ref().map(|file| &file.permissions);
                stage(path, &output.bytes, permissions)
                    .map_err(|error| self.failure(SavePhase::Stage, Some(path), Vec::new(), error))
            })
            .collect()
    }

    fn publish(
        &self,
        committed: impl FnMut(&Path, SourceId),
    ) -> std::result::Result<(), SaveFailure> {
        self.replace_staged(self.stage_all()?, committed)
    }

    fn replace_staged(
        &self,
        staged: Vec<StagedFile>,
        mut committed: impl FnMut(&Path, SourceId),
    ) -> std::result::Result<(), SaveFailure> {
        let revalidation_failure =
            |path: &Path, error| self.failure(SavePhase::Revalidate, Some(path), Vec::new(), error);
        for (path, (output, expected)) in &self.inputs {
            if DiskFile::inspect(path).map_err(|error| revalidation_failure(output, error))?
                != *expected
            {
                return Err(revalidation_failure(
                    output,
                    Error::conflict(format!("source changed since planning: {}", path.display())),
                ));
            }
        }
        for (path, output) in &self.outputs {
            let check = || -> Result<bool> {
                Ok(destination_key(path)? == output.key
                    && DiskFile::inspect(path)? == output.previous)
            };
            if !check().map_err(|error| revalidation_failure(path, error))? {
                return Err(revalidation_failure(
                    path,
                    Error::conflict("destination changed since planning"),
                ));
            }
        }

        let mut done = Vec::new();
        for ((path, output), tmp) in self.outputs.iter().zip(staged) {
            if let Err(error) = tmp.replace(path) {
                return Err(self.failure(SavePhase::Replace, Some(path), done, error.into()));
            }
            done.push(path.clone());
            committed(path, output.source);
            if let Err(error) = sync_parent(path) {
                return Err(self.failure(SavePhase::SyncDirectory, Some(path), done, error.into()));
            }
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
            if !keys.insert(key.clone()) {
                return Err(Error::conflict(format!(
                    "duplicate output {}",
                    destination.display()
                )));
            }
            paths.insert(destination, (id, key));
        }
        for key in &keys {
            if key.ancestors().skip(1).any(|p| keys.contains(p)) {
                return Err(Error::conflict(format!(
                    "file/directory collision at {}",
                    key.display()
                )));
            }
        }
        let in_place = target == SaveTarget::InPlace;
        let mut physical_targets = BTreeSet::new();
        let mut outputs = BTreeMap::new();
        let mut inputs = BTreeMap::new();
        for (path, (id, key)) in paths {
            let src = self.source(id)?;
            let previous = DiskFile::inspect(&path)?;
            if let Some(file) = &previous
                && (!physical_targets.insert(file.identity) || (in_place && file.links != 1))
            {
                return Err(Error::conflict(format!(
                    "ambiguous physical target: {}",
                    path.display()
                )));
            }
            if in_place {
                src.verify_disk_file(previous.as_ref().ok_or_else(|| {
                    Error::conflict(format!("source no longer exists: {}", path.display()))
                })?)?;
            } else if !src.memory_only {
                let origin = src.origin.path();
                if !inputs.contains_key(origin) {
                    let current = DiskFile::inspect(origin)?.ok_or_else(|| {
                        Error::conflict(format!("source no longer exists: {}", origin.display()))
                    })?;
                    if origin.extension().is_some_and(|ext| ext == "split0") {
                        for index in 1.. {
                            let part = origin.with_extension(format!("split{index}"));
                            let state = DiskFile::inspect(&part)?;
                            let last = state.is_none();
                            inputs.insert(part, (path.clone(), state));
                            if last {
                                break;
                            }
                        }
                    } else if src.origin.entry().is_none() {
                        src.verify_disk_file(&current)?;
                    }
                    inputs.insert(origin.to_owned(), (path.clone(), Some(current)));
                }
            }
            outputs.insert(
                path,
                PlannedOutput {
                    source: id,
                    bytes: encode_source(self, src, changes, packer)?,
                    key,
                    previous,
                },
            );
        }
        Ok(SavePlan {
            outputs,
            inputs,
            in_place: in_place.then(|| {
                (
                    self.identity.clone(),
                    self.source_revision(),
                    self.schema_revision(),
                )
            }),
        })
    }
    pub fn commit_in_place(&mut self, changes: &ChangeSet) -> Result<()> {
        self.plan_save(changes, SaveTarget::InPlace)?.commit(self)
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
        return Ok(doc
            .try_to_yaml_string(unity_asset_yaml::YamlLimits::default())?
            .into_bytes());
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
    stage(path, bytes, None)?.replace(path)?;
    Ok(sync_parent(path)?)
}
fn output_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
fn sync_parent(path: &Path) -> std::io::Result<()> {
    if cfg!(unix) {
        File::open(output_parent(path))?.sync_all()?;
    }
    Ok(())
}
fn stage(path: &Path, bytes: &[u8], permissions: Option<&fs::Permissions>) -> Result<StagedFile> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = output_parent(path);
    fs::create_dir_all(parent)?;
    let parent = parent.canonicalize()?;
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
    let result = (|| -> std::io::Result<()> {
        f.write_all(bytes)?;
        if cfg!(unix)
            && let Some(permissions) = permissions
        {
            f.set_permissions(permissions.clone())?;
        }
        f.sync_all()
    })();
    drop(f);
    result?;
    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &[u8] = b"--- !u!1 &1\nGameObject:\n  m_Name: Old\n";
    const EXTERNAL_EDIT: &[u8] = b"--- !u!1 &1\nGameObject:\n  m_Name: Ext\n";

    fn setup(root: &Path) -> Result<(Environment, ChangeSet)> {
        for name in ["a.asset", "b.asset", "c.asset"] {
            fs::write(root.join(name), ORIGINAL)?;
        }
        let env = Environment::load(root)?;
        let mut edit = env.edit();
        for id in env.objects()? {
            edit.set_path(id, "m_Name", "New")?;
        }
        let changes = edit.finish();
        Ok((env, changes))
    }

    #[test]
    fn source_drift_after_staging_prevents_all_replacement() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (env, changes) = setup(dir.path())?;
        for target in [
            SaveTarget::InPlace,
            SaveTarget::ExportDir(dir.path().join("out")),
        ] {
            let plan = env.plan_save(&changes, target)?;
            let paths: Vec<_> = plan.paths().map(Path::to_owned).collect();
            let staged = plan.stage_all().unwrap();
            let source = dir.path().join("b.asset");
            let modified = fs::metadata(&source)?.modified()?;
            fs::write(&source, EXTERNAL_EDIT)?;
            File::options()
                .write(true)
                .open(&source)?
                .set_modified(modified)?;

            let failure = plan
                .replace_staged(staged, |_, _| panic!("unexpected replacement"))
                .unwrap_err();
            assert_eq!(failure.phase, SavePhase::Revalidate);
            assert!(failure.committed.is_empty());
            assert_eq!(failure.failed.as_ref(), Some(&paths[1]));
            assert_eq!(failure.pending, [paths[0].clone(), paths[2].clone()]);
            assert_eq!(fs::read(&source)?, EXTERNAL_EDIT);
            assert_eq!(fs::read(dir.path().join("a.asset"))?, ORIGINAL);
            fs::write(&source, ORIGINAL)?;
            File::options()
                .write(true)
                .open(&source)?
                .set_modified(modified)?;
        }
        assert_eq!(fs::read_dir(dir.path().join("out"))?.count(), 0);
        Ok(())
    }

    #[test]
    fn replacement_failure_reports_committed_and_pending_outputs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (env, changes) = setup(dir.path())?;
        let plan = env.plan_save(&changes, SaveTarget::ExportDir(dir.path().join("out")))?;
        let paths: Vec<_> = plan.paths().map(Path::to_owned).collect();
        let staged = plan.stage_all().unwrap();
        fs::remove_file(&staged[1].0)?;

        let failure = plan.replace_staged(staged, |_, _| {}).unwrap_err();
        assert_eq!(failure.phase, SavePhase::Replace);
        assert_eq!(failure.failed.as_ref(), Some(&paths[1]));
        assert_eq!(failure.committed, [paths[0].clone()]);
        assert_eq!(failure.pending, [paths[2].clone()]);
        assert_eq!(fs::read(&paths[0])?, plan.bytes(&paths[0]).unwrap());
        assert_eq!(fs::read_dir(paths[0].parent().unwrap())?.count(), 1);
        Ok(())
    }

    #[test]
    fn in_place_rejects_hardlinks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (env, changes) = setup(dir.path())?;
        fs::hard_link(dir.path().join("a.asset"), dir.path().join("alias.asset"))?;
        assert!(matches!(
            env.plan_save(&changes, SaveTarget::InPlace),
            Err(Error::Conflict(_))
        ));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn in_place_preserves_unix_permissions_and_rejects_new_symlinks() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = tempfile::tempdir()?;
        let (mut env, changes) = setup(dir.path())?;
        let first = dir.path().join("a.asset");
        fs::set_permissions(&first, fs::Permissions::from_mode(0o640))?;
        let mut plan = env.plan_save(&changes, SaveTarget::InPlace)?;
        let staged = plan.stage_all().unwrap();
        let alias = dir.path().join("alias.asset");
        fs::rename(&first, &alias)?;
        symlink(&alias, &first)?;
        let failure = plan.replace_staged(staged, |_, _| {}).unwrap_err();
        assert_eq!(failure.phase, SavePhase::Revalidate);
        assert!(failure.committed.is_empty());
        fs::remove_file(&first)?;
        fs::rename(&alias, &first)?;
        plan.commit(&mut env)?;
        assert_eq!(fs::metadata(&first)?.permissions().mode() & 0o777, 0o640);
        Ok(())
    }
}
