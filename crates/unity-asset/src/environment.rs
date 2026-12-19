use crate::{
    binary::{ReadOptions, typetree::SchemaResolver},
    store::{basename, sibling},
    *,
};
use std::{path::Path, sync::Arc};

#[derive(Default)]
pub struct Environment {
    pub(crate) store: SourceStore,
    pub(crate) project: Option<ProjectIndex>,
    resolver: Option<Arc<dyn SchemaResolver>>,
    schema_revision: u64,
    #[cfg(feature = "builtin-tpk")]
    disable_builtin_tpk: bool,
    #[cfg(feature = "write")]
    pub(crate) identity: Arc<()>,
}
impl Environment {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get_typed<'a, T: typed::FromClass<'a>>(&'a self, id: ObjectId) -> Result<T> {
        T::from_class(self.get_object(id)?)
    }
    #[cfg(feature = "unitycn")]
    pub fn set_unitycn_key(&mut self, key: Option<[u8; 16]>) {
        let limits = binary::BundleLimits::default();
        self.store.limits = key.map_or(limits, |key| limits.with_unitycn_key(key));
    }
    #[cfg(feature = "builtin-tpk")]
    pub fn set_use_builtin_tpk(&mut self, enabled: bool) {
        if self.disable_builtin_tpk == enabled {
            self.disable_builtin_tpk = !enabled;
            self.schema_revision += 1;
            self.store.clear_schema_cache();
        }
    }
    #[cfg(feature = "typetree-gen")]
    fn add_generator<T>(
        &mut self,
        load: impl FnOnce(&mut binary::typetree::AssemblyTypeTreeGenerator) -> Result<T>,
    ) -> Result<T> {
        use binary::typetree::{AssemblyTypeTreeGenerator, CompositeTypeTreeRegistry};
        let mut generator =
            AssemblyTypeTreeGenerator::new("").with_builtin_tpk(self.options().use_builtin_tpk);
        let result = load(&mut generator)?;
        let mut chain: Vec<_> = self.resolver.take().into_iter().collect();
        chain.push(Arc::new(generator));
        self.set_schema_resolver(Some(Arc::new(CompositeTypeTreeRegistry(chain))));
        Ok(result)
    }
    #[cfg(feature = "typetree-gen")]
    pub fn load_managed_dir(&mut self, dir: impl AsRef<Path>) -> Result<usize> {
        self.add_generator(|generator| generator.load_managed_dir(dir))
    }
    #[cfg(feature = "typetree-gen")]
    pub fn load_il2cpp_metadata(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.add_generator(|generator| generator.load_il2cpp_metadata(&std::fs::read(path)?))
    }
    #[cfg(feature = "typetree-gen")]
    pub fn load_il2cpp(
        &mut self,
        binary: impl AsRef<Path>,
        metadata: impl AsRef<Path>,
    ) -> Result<()> {
        self.add_generator(|generator| {
            generator.load_il2cpp(&std::fs::read(binary)?, &std::fs::read(metadata)?)
        })
    }
    #[cfg(feature = "typetree-gen")]
    pub fn load_game_assemblies(&mut self, game_root: impl AsRef<Path>) -> Result<()> {
        self.add_generator(|generator| generator.load_game_dir(game_root))
    }
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let mut env = Self::new();
        if path.as_ref().is_dir() {
            env.load_project(path)?;
        } else {
            env.load_file(path)?;
        }
        Ok(env)
    }
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<SourceId> {
        let start = self.sources().len();
        let id = self.store.load(path.as_ref(), false)?;
        self.dependencies(start..self.sources().len())?;
        Ok(id)
    }
    pub fn load_bytes(&mut self, name: impl AsRef<Path>, data: Vec<u8>) -> Result<SourceId> {
        let origin = BinarySource::Path(name.as_ref().to_owned());
        if self.store.find(&origin).is_some() {
            return Err(Error::conflict("duplicate input name"));
        }
        let start = self.sources().len();
        let id = self.store.expand(origin, data.into(), false)?;
        for source in &mut self.store.entries[start..] {
            source.memory_only = true;
        }
        Ok(id)
    }
    /// # Safety
    /// Keep the file immutable and untruncated until all mappings and derived views are dropped.
    #[cfg(feature = "mmap")]
    pub unsafe fn load_file_mmap(&mut self, path: impl AsRef<Path>) -> Result<SourceId> {
        let path = path.as_ref().canonicalize()?;
        let bytes = unsafe { binary::SharedBytes::open_mmap(&path)? };
        let start = self.sources().len();
        let id = self.store.expand(
            BinarySource::Path(path),
            binary::DataView::from_shared(bytes),
            false,
        )?;
        self.dependencies(start..self.sources().len())?;
        Ok(id)
    }
    /// Index first. YAML documents are opened only when their contents are requested.
    pub fn load_project(&mut self, root: impl AsRef<Path>) -> Result<()> {
        let index = ProjectIndex::scan(root)?;
        let start = self.sources().len();
        for a in index.assets() {
            if a.path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.starts_with("split") && e != "split0")
            {
                continue;
            }
            if a.kind == FileKind::Yaml {
                let source = Source::new(BinarySource::Path(a.path.clone()), a.kind);
                #[cfg(feature = "write")]
                let source = {
                    let mut source = source;
                    source.fingerprint = Some(store::Fingerprint::Metadata(a.size, a.mtime));
                    source
                };
                self.store.insert(source)?;
            } else if a.kind.loadable() || a.path.extension().is_some_and(|e| e == "split0") {
                match self.store.load(&a.path, false) {
                    Err(Error::NotFound(_)) if a.kind == FileKind::Archive => continue,
                    result => {
                        result?;
                    }
                }
            }
        }
        self.project = Some(index);
        self.store.revision += 1;
        self.dependencies(start..self.sources().len())
    }
    pub(crate) fn dependencies(&mut self, sources: impl IntoIterator<Item = usize>) -> Result<()> {
        let mut pending: std::collections::VecDeque<_> = sources.into_iter().collect();
        while let Some(next) = pending.pop_front() {
            let src = &self.sources()[next];
            let mut paths = Vec::new();
            for ext in src.files.values().flat_map(|f| f.externals()) {
                if ext.path.is_empty()
                    || src
                        .files
                        .keys()
                        .any(|&i| src.file_name(i).eq_ignore_ascii_case(basename(&ext.path)))
                {
                    continue;
                }
                let path = sibling(src.origin.path(), &ext.path)?;
                if path.is_file() {
                    paths.push(path)
                }
            }
            let start = self.sources().len();
            for path in paths {
                self.store.load(&path, true)?;
            }
            pending.extend(start..self.sources().len());
        }
        Ok(())
    }
    pub fn set_schema_resolver(&mut self, resolver: Option<Arc<dyn SchemaResolver>>) {
        self.resolver = resolver;
        self.schema_revision += 1;
        self.store.clear_schema_cache()
    }
    pub fn schema_revision(&self) -> u64 {
        self.schema_revision
    }
    pub fn source_revision(&self) -> u64 {
        self.store.revision
    }
    pub(crate) fn options(&self) -> ReadOptions<'_> {
        let options = ReadOptions {
            resolver: self.resolver.as_deref(),
            ..Default::default()
        };
        #[cfg(feature = "builtin-tpk")]
        let options = options.with_builtin_tpk(!self.disable_builtin_tpk);
        options
    }
    pub fn project_index(&self) -> Option<&ProjectIndex> {
        self.project.as_ref()
    }
    pub fn source_store(&self) -> &SourceStore {
        &self.store
    }
    pub fn sources(&self) -> &[Source] {
        &self.store.entries
    }
    pub fn source(&self, id: SourceId) -> Result<&Source> {
        self.store.get(id)
    }
    pub fn snapshot(&self) -> SnapshotView<'_> {
        SnapshotView(self)
    }
    pub fn objects(&self) -> Result<Vec<ObjectId>> {
        self.objects_with_dependencies(false)
    }
    pub fn objects_with_dependencies(&self, include: bool) -> Result<Vec<ObjectId>> {
        let mut ids = Vec::new();
        for src in self
            .sources()
            .iter()
            .filter(|s| include || !s.is_dependency)
        {
            let source = src.id;
            if src.kind == FileKind::Yaml {
                ids.extend(src.document()?.entries().iter().map(|e| ObjectId::Yaml {
                    source,
                    anchor: e.anchor,
                }));
            }
            for (file_index, f) in src.serialized_files() {
                ids.extend(f.objects().iter().map(|o| ObjectId::Binary {
                    source,
                    file_index,
                    path_id: o.path_id,
                }));
            }
        }
        Ok(ids)
    }
    pub fn locator(&self, id: ObjectId) -> Result<ObjectLocator> {
        let s = self.source(id.source())?;
        let source = s.origin.clone();
        match id {
            ObjectId::Yaml { anchor, .. } if s.kind == FileKind::Yaml => {
                Ok(ObjectLocator::Yaml { source, anchor })
            }
            ObjectId::Binary {
                file_index,
                path_id,
                ..
            } if s.files.contains_key(&file_index) => Ok(if s.bundle().is_some() {
                ObjectLocator::Bundle {
                    source,
                    file_index,
                    path_id,
                }
            } else {
                ObjectLocator::Serialized { source, path_id }
            }),
            _ => Err(Error::not_found("object source")),
        }
    }
    pub fn locate(&self, loc: &ObjectLocator) -> Result<ObjectId> {
        let find = |src| {
            self.store
                .find(src)
                .ok_or_else(|| Error::not_found("locator source"))
        };
        let id = match loc {
            ObjectLocator::Yaml { source, anchor } => ObjectId::Yaml {
                source: find(source)?,
                anchor: *anchor,
            },
            ObjectLocator::Serialized { source, path_id } => ObjectId::Binary {
                source: find(source)?,
                file_index: 0,
                path_id: *path_id,
            },
            ObjectLocator::Bundle {
                source,
                file_index,
                path_id,
            } => ObjectId::Binary {
                source: find(source)?,
                file_index: *file_index,
                path_id: *path_id,
            },
        };
        if self.locator(id)? != *loc || !self.snapshot().contains(id)? {
            return Err(Error::not_found("locator object"));
        }
        Ok(id)
    }
    pub fn build_graph(&self) -> Result<ObjectGraph> {
        ObjectGraph::project(&self.snapshot())
    }
    #[cfg(feature = "write")]
    pub fn edit(&self) -> EditSession<'_> {
        EditSession::new(self)
    }
}
